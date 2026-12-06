#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod analysis;
mod local_file;
mod session;

use local_file::{DiskSource, FileReference};
use muvuel_core::{Diagnostic, MAX_BYTES, Node, Page, PagedJson, SourcePage};
use serde::Serialize;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufWriter, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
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
    large: Option<OpenedSource>,
    disk_only: bool,
}

#[derive(Serialize)]
#[serde(untagged)]
enum OpenedSource {
    File(FileReference),
    Memory { bytes: usize },
}

const OPEN_BUDGET: usize = 256 * 1024 * 1024;

#[derive(Clone)]
enum LargeDocument {
    Indexed(Arc<PagedJson>),
    Disk(Arc<DiskSource>),
}

impl LargeDocument {
    fn indexed(self) -> Result<Arc<PagedJson>, String> {
        match self {
            Self::Indexed(document) => Ok(document),
            Self::Disk(_) => Err("This file is open for text browsing and Find.".into()),
        }
    }

    fn disk_only(&self) -> bool {
        matches!(self, Self::Disk(_))
    }
}

#[derive(Clone, Default)]
struct LargeFiles {
    documents: Arc<Mutex<HashMap<u32, LargeDocument>>>,
    refill: Arc<Mutex<()>>,
}

impl LargeFiles {
    fn remaining(&self) -> Result<usize, String> {
        let files = self
            .documents
            .lock()
            .map_err(|_| "Could not access open files.")?;
        let retained = files
            .values()
            .filter_map(|file| match file {
                LargeDocument::Indexed(document) => Some(document.retained_bytes()),
                LargeDocument::Disk(_) => None,
            })
            .sum::<usize>();
        Ok(OPEN_BUDGET.saturating_sub(retained))
    }

    fn insert(&self, id: u32, reference: &FileReference, mut file: File) -> Result<bool, String> {
        let remaining = self.remaining()?;
        let mut document = LargeDocument::Disk(Arc::new(DiskSource::new(reference.clone())));
        if reference.bytes <= (remaining / 2) as u64 {
            let source = reference.read_all(&mut file)?;
            let indexed = PagedJson::with_budget(source, remaining);
            if indexed.retained_bytes() <= remaining {
                document = LargeDocument::Indexed(Arc::new(indexed));
            }
        }
        let disk_only = document.disk_only();
        self.documents
            .lock()
            .map_err(|_| "Could not access open files.")?
            .insert(id, document);
        Ok(disk_only)
    }

    fn get(&self, id: u32) -> Option<LargeDocument> {
        self.documents.lock().ok()?.get(&id).cloned()
    }

    fn require(&self, id: u32) -> Result<LargeDocument, String> {
        self.get(id)
            .ok_or_else(|| "The file has not finished loading.".into())
    }
}

#[tauri::command]
async fn open_file(
    app: AppHandle,
    id: u32,
    path: Option<PathBuf>,
    files: State<'_, LargeFiles>,
) -> Result<Option<OpenedFile>, String> {
    let files = files.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let path = match path {
            Some(path) => path,
            None => match pick_file(&app)? {
                Some(path) => path,
                None => return Ok(None),
            },
        };
        let _refill = files
            .refill
            .lock()
            .map_err(|_| "Could not start reading a file.")?;
        let (reference, mut file) = FileReference::open(&path)?;
        let title = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Imported JSON")
            .into();
        if reference.bytes <= MAX_BYTES as u64 {
            return Ok(Some(OpenedFile {
                title,
                source: reference.read_all(&mut file)?,
                large: None,
                disk_only: false,
            }));
        }
        let disk_only = files.insert(id, &reference, file)?;
        Ok(Some(OpenedFile {
            title,
            source: String::new(),
            large: Some(OpenedSource::File(reference)),
            disk_only,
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
    private_tab: Option<bool>,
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
        if private_tab.unwrap_or(false) {
            let remaining = files.remaining()?;
            let limit = "This private import exceeds the available memory. Close another tab and try again.";
            if source.capacity() > remaining / 2 {
                return Err(limit.into());
            }
            let bytes = source.len();
            let document = PagedJson::with_budget(source, remaining);
            if document.retained_bytes() > remaining {
                return Err(limit.into());
            }
            files.documents
                .lock()
                .map_err(|_| "Could not access open files.")?
                .insert(id, LargeDocument::Indexed(Arc::new(document)));
            return Ok(OpenedFile {
                title,
                source: String::new(),
                large: Some(OpenedSource::Memory { bytes }),
                disk_only: false,
            });
        }
        let reference = store.keep_paste(&source)?;
        drop(source);
        match reference
            .reopen()
            .and_then(|file| files.insert(id, &reference, file))
        {
            Ok(disk_only) => Ok(OpenedFile {
                title,
                source: String::new(),
                large: Some(OpenedSource::File(reference)),
                disk_only,
            }),
            Err(error) => {
                let _ = std::fs::remove_file(&reference.path);
                Err(error)
            }
        }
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
) -> Result<bool, String> {
    if let Some(document) = files.get(id) {
        return Ok(document.disk_only());
    }
    let store = store.inner().clone();
    let files = files.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _refill = files
            .refill
            .lock()
            .map_err(|_| "Could not start restoring the file.")?;
        if let Some(document) = files.get(id) {
            return Ok(document.disk_only());
        }
        let reference = store.large_file(id)?;
        files.insert(id, &reference, reference.reopen()?)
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
    let document = files.require(id)?.indexed()?;
    Ok(match document.page(scope, offset) {
        Ok(page) => LargeInspection::Page(page),
        Err(diagnostic) => LargeInspection::Invalid {
            diagnostic: diagnostic.clone(),
        },
    })
}

#[tauri::command]
async fn large_source(
    id: u32,
    position: usize,
    end: Option<usize>,
    formatted: Option<bool>,
    folds: Option<Vec<(usize, usize)>>,
    files: State<'_, LargeFiles>,
) -> Result<SourcePage, String> {
    let document = files.require(id)?;
    match document {
        LargeDocument::Indexed(document) if formatted.unwrap_or(false) => document
            .formatted_source_with_folds(position, end, folds.as_deref().unwrap_or_default()),
        LargeDocument::Indexed(document) => {
            Ok(document.source_with_folds(position, end, folds.as_deref().unwrap_or_default()))
        }
        LargeDocument::Disk(file) => {
            tauri::async_runtime::spawn_blocking(move || file.page(position, end))
                .await
                .map_err(|_| "Reading the JSON window was interrupted.")?
        }
    }
}

#[tauri::command]
async fn copy_source_folds(
    id: u32,
    folds: Vec<(usize, usize)>,
    formatted: bool,
    files: State<'_, LargeFiles>,
) -> Result<Vec<String>, String> {
    let document = files.require(id)?.indexed()?;
    tauri::async_runtime::spawn_blocking(move || {
        folds
            .into_iter()
            .map(|(open, close)| document.copy_fold(open, close, formatted))
            .collect()
    })
    .await
    .map_err(|_| "Copying the folded JSON was interrupted.")?
}

#[tauri::command]
async fn prepare_format(id: u32, files: State<'_, LargeFiles>) -> Result<(), String> {
    let document = files.require(id)?.indexed()?;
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
    let document = files.require(id)?.indexed()?;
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
    fn opens_a_file_over_the_index_budget_without_buffering_it() {
        use std::io::{Seek, SeekFrom};
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let tail = 148 * 1024 * 1024;
        file.seek(SeekFrom::Start(tail)).unwrap();
        file.write_all(b"[42]").unwrap();
        let files = LargeFiles::default();
        let (reference, opened) = FileReference::open(file.path()).unwrap();
        assert!(files.insert(1, &reference, opened).unwrap());
        let LargeDocument::Disk(source) = files.require(1).unwrap() else {
            panic!("file was buffered")
        };
        let page = serde_json::to_value(source.page(tail as usize, None).unwrap()).unwrap();
        assert_eq!(page["text"], "[42]");
        assert_eq!(files.remaining().unwrap(), OPEN_BUDGET);
    }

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
            let script = if std::env::var_os("MUVUEL_SMOKE_RESTORE").is_some() {
                "import('/tests/desktop-navigation.js?restore')"
            } else if std::env::var_os("MUVUEL_SMOKE").is_some() {
                "import('/tests/desktop-navigation.js?smoke')"
            } else if std::env::var_os("MUVUEL_BENCH_ANALYSIS").is_some() {
                "import('/tests/desktop-navigation.js?analysis')"
            } else {
                "import('/tests/desktop-navigation.js')"
            };
            let script = format!("{script}.catch(error => window.__TAURI_INTERNALS__.invoke('plugin:event|emit', {{ event: 'desktop-smoke', payload: String(error) }}))");
            if let Err(error) = webview.eval(script) {
                eprintln!("Could not start desktop checks: {error}");
            }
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
                let handle = app.handle().clone();
                app.listen("desktop-smoke", move |event| {
                    println!("DESKTOP_SMOKE {}", event.payload());
                    if event.payload() != "true" {
                        handle.exit(1);
                    } else if let Some(window) = handle.get_webview_window("main") {
                        let _ = window.close();
                    }
                });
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
            copy_source_folds,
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
