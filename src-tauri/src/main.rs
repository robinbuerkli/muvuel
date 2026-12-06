#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod analysis;
mod session;

use muvuel_core::{Diagnostic, MAX_BYTES, MAX_FILE_BYTES, Node, Page, PagedJson, SourcePage};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::File,
    io::{BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};
use tauri::{AppHandle, Manager, State};
#[cfg(debug_assertions)]
use tauri::{Listener, webview::PageLoadEvent};
use tauri_plugin_dialog::DialogExt;

#[derive(Serialize)]
#[serde(untagged)]
enum Inspection {
    Tree { nodes: Vec<Node> },
    Invalid { diagnostic: Diagnostic },
}

#[tauri::command]
async fn inspect(source: String) -> Result<Inspection, String> {
    tauri::async_runtime::spawn_blocking(move || match muvuel_core::inspect(&source) {
        Ok(nodes) => Inspection::Tree { nodes },
        Err(diagnostic) => Inspection::Invalid { diagnostic },
    })
    .await
    .map_err(|_| "Inspection was interrupted.".into())
}

#[derive(Serialize)]
struct OpenedFile {
    title: String,
    source: String,
    large: Option<FileReference>,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
struct FileReference {
    path: PathBuf,
    bytes: u64,
    modified: Option<SystemTime>,
}

#[derive(Clone, Default)]
struct LargeFiles {
    documents: Arc<Mutex<HashMap<u32, Arc<PagedJson>>>>,
    refill: Arc<Mutex<()>>,
}

impl LargeFiles {
    fn insert(&self, id: u32, document: PagedJson) -> Result<(), String> {
        let mut files = self
            .documents
            .lock()
            .map_err(|_| "Could not access open files.")?;
        let retained = files
            .iter()
            .filter(|&(&key, _)| key != id)
            .map(|(_, file)| file.retained_bytes())
            .sum::<usize>();
        if retained + document.retained_bytes() > 256 * 1024 * 1024 {
            return Err(
                "Close a read-only tab to free memory before opening another large file.".into(),
            );
        }
        files.insert(id, Arc::new(document));
        Ok(())
    }

    fn get(&self, id: u32) -> Option<Arc<PagedJson>> {
        self.documents.lock().ok()?.get(&id).cloned()
    }
}

fn read_file(
    path: &Path,
    expected: Option<&FileReference>,
) -> Result<(FileReference, String), String> {
    if !path.is_file() {
        return Err("Choose an available regular local file.".into());
    }
    let file = File::open(path).map_err(|_| "Could not open this file.")?;
    let metadata = file
        .metadata()
        .map_err(|_| "Could not read file metadata.")?;
    if !metadata.is_file() {
        return Err("Choose a regular local file.".into());
    }
    let reference = FileReference {
        path: path.to_owned(),
        bytes: metadata.len(),
        modified: metadata.modified().ok(),
    };
    if expected.is_some_and(|expected| *expected != reference) {
        return Err(
            "The original file changed. Open it again to inspect its current contents.".into(),
        );
    }
    if reference.bytes > MAX_FILE_BYTES as u64 {
        return Err("Files can be up to 100 MiB in read-only mode.".into());
    }
    let mut bytes = Vec::with_capacity(reference.bytes as usize);
    (&file)
        .take(reference.bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read this file.")?;
    let after = file
        .metadata()
        .map_err(|_| "Could not read file metadata.")?;
    if bytes.len() as u64 != reference.bytes || after.modified().ok() != reference.modified {
        return Err("The file changed while opening. Try again.".into());
    }
    let source = String::from_utf8(bytes).map_err(|_| "Choose a UTF-8 JSON file.")?;
    Ok((reference, source))
}

#[tauri::command]
async fn open_file(
    app: AppHandle,
    id: u32,
    files: State<'_, LargeFiles>,
) -> Result<Option<OpenedFile>, String> {
    let files = files.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let Some(path) = pick_file(&app)? else {
            return Ok(None);
        };
        let _refill = files
            .refill
            .lock()
            .map_err(|_| "Could not start reading a file.")?;
        let (reference, source) = read_file(&path, None)?;
        let title = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Imported JSON")
            .into();
        if source.len() <= MAX_BYTES {
            return Ok(Some(OpenedFile {
                title,
                source,
                large: None,
            }));
        }
        files.insert(id, PagedJson::new(source))?;
        Ok(Some(OpenedFile {
            title,
            source: String::new(),
            large: Some(reference),
        }))
    })
    .await
    .map_err(|_| "Opening the file was interrupted.".to_string())?
}

fn pick_file(app: &AppHandle) -> Result<Option<PathBuf>, String> {
    #[cfg(debug_assertions)]
    if let Some(path) = benchmark_fixture() {
        return Ok(Some(path));
    }
    app.dialog()
        .file()
        .add_filter("JSON", &["json", "geojson"])
        .blocking_pick_file()
        .map(|file| file.into_path().map_err(|_| "Choose a local file.".into()))
        .transpose()
}

#[cfg(debug_assertions)]
fn benchmark_fixture() -> Option<PathBuf> {
    std::env::var_os("MUVUEL_TEST_DATA_DIR")?;
    std::env::var_os("MUVUEL_BENCH_FILE").map(PathBuf::from)
}

#[tauri::command]
async fn paste_large(
    id: u32,
    title: String,
    source: String,
    store: State<'_, session::Store>,
    files: State<'_, LargeFiles>,
) -> Result<OpenedFile, String> {
    if source.len() > 16 * 1024 * 1024 {
        return Err("Use Open file for JSON larger than 16 MiB.".into());
    }
    let store = store.inner().clone();
    let files = files.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _refill = files
            .refill
            .lock()
            .map_err(|_| "Could not start reading the paste.")?;
        let reference = store.keep_paste(&source)?;
        if let Err(error) = files.insert(id, PagedJson::new(source)) {
            let _ = std::fs::remove_file(&reference.path);
            return Err(error);
        }
        Ok(OpenedFile {
            title,
            source: String::new(),
            large: Some(reference),
        })
    })
    .await
    .map_err(|_| "Reading the pasted JSON was interrupted.".to_string())?
}

#[derive(Serialize)]
#[serde(untagged)]
enum LargeInspection {
    Page(Page),
    Invalid { diagnostic: Diagnostic },
}

#[tauri::command]
async fn restore_large(
    id: u32,
    store: State<'_, session::Store>,
    files: State<'_, LargeFiles>,
) -> Result<(), String> {
    if files.get(id).is_some() {
        return Ok(());
    }
    let store = store.inner().clone();
    let files = files.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _refill = files
            .refill
            .lock()
            .map_err(|_| "Could not start restoring the file.")?;
        if files.get(id).is_some() {
            return Ok(());
        }
        let reference = store.large_file(id)?;
        let (_, source) = read_file(&reference.path, Some(&reference))?;
        files.insert(id, PagedJson::new(source))
    })
    .await
    .map_err(|_| "Restoring the file was interrupted.".to_string())?
}

#[tauri::command]
fn large_page(
    id: u32,
    scope: u32,
    offset: usize,
    files: State<'_, LargeFiles>,
) -> Result<LargeInspection, String> {
    let document = files.get(id).ok_or("The file has not finished loading.")?;
    Ok(match document.page(scope, offset) {
        Ok(page) => LargeInspection::Page(page),
        Err(diagnostic) => LargeInspection::Invalid {
            diagnostic: diagnostic.clone(),
        },
    })
}

#[tauri::command]
fn large_source(
    id: u32,
    position: usize,
    end: Option<usize>,
    formatted: Option<bool>,
    files: State<'_, LargeFiles>,
) -> Result<SourcePage, String> {
    let document = files.get(id).ok_or("The file has not finished loading.")?;
    if formatted.unwrap_or(false) {
        document.formatted_source_range(position, end)
    } else {
        Ok(document.source_range(position, end))
    }
}

#[tauri::command]
async fn prepare_format(id: u32, files: State<'_, LargeFiles>) -> Result<(), String> {
    let document = files.get(id).ok_or("The file has not finished loading.")?;
    tauri::async_runtime::spawn_blocking(move || document.prepare_format())
        .await
        .map_err(|_| "Preparing the preview was interrupted.")?
}

#[tauri::command]
fn close_large(id: u32, files: State<'_, LargeFiles>) {
    if let Ok(mut files) = files.documents.lock() {
        files.remove(&id);
    }
}

#[tauri::command]
async fn format_draft(source: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || muvuel_core::format_json(&source))
        .await
        .map_err(|_| "Formatting was interrupted.".to_string())?
}

#[tauri::command]
async fn export_formatted(
    app: AppHandle,
    id: u32,
    title: String,
    files: State<'_, LargeFiles>,
) -> Result<(), String> {
    let document = files.get(id).ok_or("The file has not finished loading.")?;
    tauri::async_runtime::spawn_blocking(move || {
        save_json(&app, title, |output| document.write_formatted(output))
    })
    .await
    .map_err(|_| "Export was interrupted.".to_string())?
}

#[tauri::command]
async fn export_draft(app: AppHandle, title: String, source: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        if source.len() > MAX_BYTES {
            return Err("This preview supports exports up to 1 MiB.".into());
        }
        save_json(&app, title, |output| {
            output
                .write_all(source.as_bytes())
                .map_err(|_| "Could not write the export.".into())
        })
    })
    .await
    .map_err(|_| "Export was interrupted.".to_string())?
}

fn save_json(
    app: &AppHandle,
    title: String,
    write: impl FnOnce(&mut BufWriter<&mut File>) -> Result<(), String>,
) -> Result<(), String> {
    save_json_checked(app, title, write, || false)
}

fn save_json_checked(
    app: &AppHandle,
    title: String,
    write: impl FnOnce(&mut BufWriter<&mut File>) -> Result<(), String>,
    cancelled: impl Fn() -> bool,
) -> Result<(), String> {
    let Some(file) = app
        .dialog()
        .file()
        .add_filter("JSON", &["json"])
        .set_file_name(title)
        .blocking_save_file()
    else {
        return Ok(());
    };
    let path = file.into_path().map_err(|_| "Choose a local file.")?;
    write_json_file(path, write, cancelled)
}

fn write_json_file(
    path: PathBuf,
    write: impl FnOnce(&mut BufWriter<&mut File>) -> Result<(), String>,
    cancelled: impl FnOnce() -> bool,
) -> Result<(), String> {
    let parent = path.parent().ok_or("Choose an export folder.")?;
    let failed = |_| "Could not write the export.";
    let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(failed)?;
    {
        let mut output = BufWriter::new(temporary.as_file_mut());
        write(&mut output)?;
        output.flush().map_err(failed)?;
    }
    temporary.as_file().sync_all().map_err(failed)?;
    if cancelled() {
        return Err("Export cancelled.".into());
    }
    temporary
        .persist(path)
        .map_err(|_| "Could not replace the export file.")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_and_cancelled_exports_preserve_the_destination() {
        let folder = tempfile::tempdir().unwrap();
        let destination = folder.path().join("result.json");
        std::fs::write(&destination, "old").unwrap();
        assert!(
            write_json_file(
                destination.clone(),
                |output| {
                    output.write_all(b"[").unwrap();
                    Err("write failed".into())
                },
                || false
            )
            .is_err()
        );
        assert_eq!(std::fs::read_to_string(&destination).unwrap(), "old");
        let write = |output: &mut BufWriter<&mut File>| {
            output.write_all(b"[true]").unwrap();
            Ok(())
        };
        assert!(write_json_file(destination.clone(), write, || true).is_err());
        assert_eq!(std::fs::read_to_string(&destination).unwrap(), "old");
        write_json_file(destination.clone(), write, || false).unwrap();
        assert_eq!(std::fs::read_to_string(&destination).unwrap(), "[true]");
    }
}

#[tauri::command]
async fn load_session(
    store: State<'_, session::Store>,
) -> Result<Option<session::Workspace>, String> {
    let store = store.inner().clone();
    tauri::async_runtime::spawn_blocking(move || store.reopen())
        .await
        .map_err(|_| "Session restore was interrupted.".to_string())?
}

#[tauri::command]
async fn save_session(
    workspace: session::Workspace,
    store: State<'_, session::Store>,
) -> Result<(), String> {
    let store = store.inner().clone();
    tauri::async_runtime::spawn_blocking(move || store.save(workspace))
        .await
        .map_err(|_| "Session save was interrupted.".to_string())?
}

fn main() {
    let builder = tauri::Builder::default();
    #[cfg(debug_assertions)]
    let builder = builder.on_page_load(|webview, payload| {
        if payload.event() == PageLoadEvent::Finished && benchmark_fixture().is_some() {
            let script = if std::env::var_os("MUVUEL_BENCH_ANALYSIS").is_some() {
                "import('/tests/desktop-navigation.js?analysis')"
            } else {
                "import('/tests/desktop-navigation.js')"
            };
            let _ = webview.eval(script);
        }
    });
    builder
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let mut directory = app.path().app_local_data_dir()?;
            if cfg!(debug_assertions)
                && let Some(test_directory) = std::env::var_os("MUVUEL_TEST_DATA_DIR")
            {
                directory = test_directory.into();
            }
            app.manage(session::Store::new(directory));
            app.manage(LargeFiles::default());
            app.manage(analysis::Jobs::default());
            #[cfg(debug_assertions)]
            if benchmark_fixture().is_some() {
                app.listen("navigation-benchmark", |event| {
                    println!("NAVIGATION_BENCHMARK {}", event.payload());
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            inspect,
            open_file,
            paste_large,
            restore_large,
            large_page,
            large_source,
            prepare_format,
            close_large,
            format_draft,
            export_formatted,
            export_draft,
            analysis::find_in_document,
            analysis::cancel_analysis,
            analysis::query_records,
            analysis::record_page,
            analysis::release_table,
            analysis::copy_records,
            analysis::export_records,
            load_session,
            save_session
        ])
        .run(tauri::generate_context!())
        .expect("could not start Muvuel");
}
