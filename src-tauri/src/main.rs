#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "macos")]
mod about;
mod analysis;
mod coordinate_map;
mod csv_import;
mod local_file;
mod session;
mod tabular_import;
mod xlsx_import;

use local_file::{DiskSource, FileReference};
use muvuel_core::{
    Diagnostic, DiskJson, MAX_BYTES, Node, Page, PagedJson, PagedXml, PayloadFormat, SourcePage,
};
use serde::Serialize;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufWriter, Read, Seek, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tauri::{
    AppHandle, Manager, State,
    ipc::{InvokeBody, Request},
};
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
async fn inspect(source: String, format: Option<PayloadFormat>) -> Result<Inspection, String> {
    tauri::async_runtime::spawn_blocking(move || {
        match if format == Some(PayloadFormat::Xml) {
            muvuel_core::inspect_xml(&source)
        } else {
            muvuel_core::inspect(&source)
        } {
            Ok(nodes) => Inspection::Tree { nodes },
            Err(diagnostic) => Inspection::Invalid { diagnostic },
        }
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
    format: PayloadFormat,
    #[serde(skip_serializing_if = "Option::is_none")]
    records_scope: Option<u32>,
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
    Xml(Arc<PagedXml>),
    PendingXml(Arc<DiskSource>),
    Disk(Arc<DiskSource>),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum LargeMode {
    Indexed,
    Text,
    DiskStructure,
}

impl LargeDocument {
    fn mode(&self) -> LargeMode {
        match self {
            Self::Disk(source) if source.json.get().is_some() => LargeMode::DiskStructure,
            Self::Disk(_) | Self::PendingXml(_) => LargeMode::Text,
            _ => LargeMode::Indexed,
        }
    }

    fn indexed(self) -> Result<Arc<PagedJson>, String> {
        match self {
            Self::Indexed(document) => Ok(document),
            _ => Err("This action requires indexed JSON.".into()),
        }
    }

    fn disk_only(&self) -> bool {
        matches!(self.mode(), LargeMode::Text)
    }
}

#[derive(Clone, Default)]
struct LargeFiles {
    documents: Arc<Mutex<HashMap<u32, LargeDocument>>>,
    refill: Arc<Mutex<()>>,
    json_worker: Arc<tauri::async_runtime::Mutex<()>>,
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
                LargeDocument::Xml(document) => Some(document.retained_bytes()),
                _ => None,
            })
            .sum::<usize>();
        Ok(OPEN_BUDGET.saturating_sub(retained))
    }

    fn insert(
        &self,
        id: u32,
        reference: &FileReference,
        mut file: File,
        format: PayloadFormat,
    ) -> Result<bool, String> {
        let remaining = self.remaining()?;
        let indexed = if format == PayloadFormat::Json && reference.bytes <= (remaining / 2) as u64
        {
            let source = reference.read_all(&mut file)?;
            let indexed = PagedJson::with_budget(source, remaining);
            (!indexed.exceeded_budget() && indexed.retained_bytes() <= remaining).then_some(indexed)
        } else {
            None
        };
        let document = if let Some(indexed) = indexed {
            LargeDocument::Indexed(Arc::new(indexed))
        } else {
            let disk = Arc::new(DiskSource::new(reference.clone(), file)?);
            match format {
                PayloadFormat::Json => LargeDocument::Disk(disk),
                PayloadFormat::Xml => LargeDocument::PendingXml(disk),
            }
        };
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

    fn open_read_only(
        &self,
        id: u32,
        title: String,
        reference: FileReference,
        file: File,
        format: PayloadFormat,
    ) -> Result<OpenedFile, String> {
        let disk_only = self.insert(id, &reference, file, format)?;
        Ok(self.opened(id, title, OpenedSource::File(reference), disk_only, format))
    }

    fn open_in_memory(
        &self,
        id: u32,
        title: String,
        source: String,
        format: PayloadFormat,
    ) -> Result<OpenedFile, String> {
        let remaining = self.remaining()?;
        let bytes = source.len();
        let limit =
            "This private import exceeds the available memory. Close another tab and try again.";
        if source.capacity() > remaining / 2 {
            return Err(limit.into());
        }
        let document = if format == PayloadFormat::Xml {
            let indexed = PagedXml::new(source, remaining);
            if indexed.retained_bytes() > remaining {
                return Err(limit.into());
            }
            LargeDocument::Xml(Arc::new(indexed))
        } else {
            let indexed = PagedJson::with_budget(source, remaining);
            if indexed.retained_bytes() > remaining {
                return Err(limit.into());
            }
            LargeDocument::Indexed(Arc::new(indexed))
        };
        self.documents
            .lock()
            .map_err(|_| "Could not access open files.")?
            .insert(id, document);
        Ok(self.opened(id, title, OpenedSource::Memory { bytes }, false, format))
    }

    fn opened(
        &self,
        id: u32,
        title: String,
        large: OpenedSource,
        disk_only: bool,
        format: PayloadFormat,
    ) -> OpenedFile {
        let records_scope = match self.get(id) {
            Some(LargeDocument::Indexed(document)) if has_extension(&title, "csv") => {
                document.records_scope_at(&[])
            }
            Some(LargeDocument::Indexed(document)) if has_extension(&title, "har") => {
                document.records_scope_at(&["log".into(), "entries".into()])
            }
            _ => None,
        };
        OpenedFile {
            title,
            source: String::new(),
            large: Some(large),
            disk_only,
            format,
            records_scope,
        }
    }
}

fn has_extension(title: &str, extension: &str) -> bool {
    std::path::Path::new(title)
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case(extension))
}

fn open_snapshot(
    store: Option<&session::Store>,
    files: &LargeFiles,
    id: u32,
    title: String,
    source: String,
) -> Result<OpenedFile, String> {
    let (source, format) = if has_extension(&title, "csv") {
        (csv_import::to_json(&source)?, PayloadFormat::Json)
    } else if has_extension(&title, "har") {
        (source, PayloadFormat::Json)
    } else {
        let format = PayloadFormat::detect(
            &title,
            &source[..source.floor_char_boundary(4096.min(source.len()))],
        );
        (source, format)
    };
    keep_snapshot(store, files, id, title, source, format)
}

fn keep_snapshot(
    store: Option<&session::Store>,
    files: &LargeFiles,
    id: u32,
    title: String,
    source: String,
    format: PayloadFormat,
) -> Result<OpenedFile, String> {
    let Some(store) = store else {
        return files.open_in_memory(id, title, source, format);
    };
    let reference = store.keep_paste(&source)?;
    drop(source);
    let path = reference.path.clone();
    let result = reference
        .reopen()
        .and_then(|file| files.open_read_only(id, title, reference, file, format));
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    }
    result
}

fn keep_workbook(
    store: Option<&session::Store>,
    files: &LargeFiles,
    id: u32,
    title: String,
    (source, first_table): (String, Option<String>),
) -> Result<OpenedFile, String> {
    let mut opened = keep_snapshot(store, files, id, title, source, PayloadFormat::Json)?;
    if let (Some(LargeDocument::Indexed(document)), Some(sheet)) = (files.get(id), first_table) {
        opened.records_scope = document.records_scope_at(&[sheet]);
    }
    Ok(opened)
}

#[tauri::command]
async fn open_file(
    app: AppHandle,
    id: u32,
    path: Option<PathBuf>,
    private_tab: Option<bool>,
    store: State<'_, session::Store>,
    files: State<'_, LargeFiles>,
) -> Result<Option<OpenedFile>, String> {
    let store = store.inner().clone();
    let files = files.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let snapshot_store = (!private_tab.unwrap_or(false)).then_some(&store);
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
        let title: String = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Imported document")
            .into();
        if has_extension(&title, "xlsx") {
            if reference.bytes > tabular_import::MAX_INPUT_BYTES as u64 {
                return Err(xlsx_import::INPUT_LIMIT.into());
            }
            let workbook = xlsx_import::to_json(&reference.read_bytes(&mut file)?)?;
            return keep_workbook(snapshot_store, &files, id, title, workbook).map(Some);
        }
        if has_extension(&title, "csv") {
            if reference.bytes > tabular_import::MAX_INPUT_BYTES as u64 {
                return Err(
                    "CSV import supports up to 16 MiB. Split the file and reopen it.".into(),
                );
            }
            let source = reference.read_all(&mut file)?;
            return open_snapshot(snapshot_store, &files, id, title, source).map(Some);
        }
        if has_extension(&title, "har") {
            return files
                .open_read_only(id, title, reference, file, PayloadFormat::Json)
                .map(Some);
        }
        let mut prefix = [0; 4096];
        let count = file
            .read(&mut prefix)
            .map_err(|_| "Could not read the document format.")?;
        file.rewind()
            .map_err(|_| "Could not return to the start of the document.")?;
        let format = PayloadFormat::detect(&title, &String::from_utf8_lossy(&prefix[..count]));
        if reference.bytes <= MAX_BYTES as u64 {
            return Ok(Some(OpenedFile {
                title,
                source: reference.read_all(&mut file)?,
                large: None,
                disk_only: false,
                format,
                records_scope: None,
            }));
        }
        files
            .open_read_only(id, title, reference, file, format)
            .map(Some)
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
        .add_filter(
            "Supported documents",
            &["json", "geojson", "xml", "csv", "xlsx", "har"],
        )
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
    if source.len() > 16 * MAX_BYTES {
        return Err("Use Open file for documents larger than 16 MiB.".into());
    }
    let store = store.inner().clone();
    let files = files.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _refill = files
            .refill
            .lock()
            .map_err(|_| "Could not start reading the paste.")?;
        let snapshot_store = (!private_tab.unwrap_or(false)).then_some(&store);
        open_snapshot(snapshot_store, &files, id, title, source)
    })
    .await
    .map_err(|_| "Reading the pasted JSON was interrupted.".to_string())?
}

#[tauri::command]
async fn import_xlsx(
    request: Request<'_>,
    store: State<'_, session::Store>,
    files: State<'_, LargeFiles>,
) -> Result<OpenedFile, String> {
    let InvokeBody::Raw(payload) = request.body() else {
        return Err("Expected binary XLSX data.".into());
    };
    let boundary = payload
        .iter()
        .take(4096)
        .position(|byte| *byte == b'\n')
        .ok_or("Missing XLSX import details.")?;
    let (metadata, bytes) = (&payload[..boundary], &payload[boundary + 1..]);
    let (id, title, private_tab): (u32, String, bool) =
        serde_json::from_slice(metadata).map_err(|_| "Invalid XLSX import details.")?;
    if !has_extension(&title, "xlsx") {
        return Err("Choose an XLSX workbook.".into());
    }
    if bytes.len() > tabular_import::MAX_INPUT_BYTES {
        return Err(xlsx_import::INPUT_LIMIT.into());
    }
    let bytes = bytes.to_vec();
    let store = store.inner().clone();
    let files = files.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _refill = files
            .refill
            .lock()
            .map_err(|_| "Could not start reading a file.")?;
        let workbook = xlsx_import::to_json(&bytes)?;
        keep_workbook(
            (!private_tab).then_some(&store),
            &files,
            id,
            title,
            workbook,
        )
    })
    .await
    .map_err(|_| "Opening the workbook was interrupted.".to_string())?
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
    format: Option<PayloadFormat>,
    replace: Option<bool>,
    store: State<'_, session::Store>,
    files: State<'_, LargeFiles>,
) -> Result<LargeMode, String> {
    if !replace.unwrap_or(false)
        && let Some(document) = files.get(id)
    {
        return Ok(document.mode());
    }
    let store = store.inner().clone();
    let files = files.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _refill = files
            .refill
            .lock()
            .map_err(|_| "Could not start restoring the file.")?;
        if !replace.unwrap_or(false)
            && let Some(document) = files.get(id)
        {
            return Ok(document.mode());
        }
        let reference = store.large_file(id)?;
        let file = reference.reopen()?;
        if replace.unwrap_or(false) {
            files
                .documents
                .lock()
                .map_err(|_| "Could not access open files.")?
                .remove(&id);
        }
        files.insert(id, &reference, file, format.unwrap_or_default())?;
        Ok(files.require(id)?.mode())
    })
    .await
    .map_err(|_| "Restoring the file was interrupted.".to_string())?
}

impl LargeFiles {
    fn finish_json(&self, id: u32, disk: &Arc<DiskSource>) -> Result<(), String> {
        let current =
            || matches!(self.get(id), Some(LargeDocument::Disk(open)) if Arc::ptr_eq(&open, disk));
        if !current() || disk.json.get().is_some() {
            return Ok(());
        }
        let temporary = || {
            tempfile::tempfile()
                .map_err(|error| format!("Could not create a temporary Structure index. {error}"))
        };
        let reference = &disk.reference;
        let mut source = disk.reopen()?;
        let (json, lines) = DiskJson::build(
            (&mut source).take(reference.bytes),
            temporary()?,
            temporary()?,
            || !current(),
        )
        .map_err(|error| {
            format!(
                "Could not index JSON at byte {}. {}",
                error.offset + 1,
                error.message
            )
        })?;
        reference.unchanged(&source)?;
        disk.reopen()?;
        let documents = self
            .documents
            .lock()
            .map_err(|_| "Could not access open files.")?;
        if matches!(documents.get(&id), Some(LargeDocument::Disk(open)) if Arc::ptr_eq(open, disk))
        {
            disk.install_json(json, lines)?;
        }
        Ok(())
    }

    fn finish_xml(&self, id: u32) -> Result<bool, String> {
        let _refill = self
            .refill
            .lock()
            .map_err(|_| "Could not start XML indexing.")?;
        let LargeDocument::PendingXml(disk) = self.require(id)? else {
            return Ok(self.require(id)?.disk_only());
        };
        let remaining = self.remaining()?;
        if disk.reference.bytes > (remaining / 2) as u64 {
            return Ok(true);
        }
        let current = || matches!(self.get(id), Some(LargeDocument::PendingXml(open)) if Arc::ptr_eq(&open, &disk));
        let source = disk.reference.read_all(&mut disk.reopen()?)?;
        let xml = PagedXml::with_cancel(source, remaining, || !current());
        if xml.exceeded_budget() || xml.retained_bytes() > remaining {
            return Ok(true);
        }
        let mut documents = self
            .documents
            .lock()
            .map_err(|_| "Could not access open files.")?;
        if matches!(documents.get(&id), Some(LargeDocument::PendingXml(current)) if Arc::ptr_eq(current, &disk))
        {
            documents.insert(id, LargeDocument::Xml(Arc::new(xml)));
            return Ok(false);
        }
        Ok(true)
    }
}

#[tauri::command]
async fn index_json(id: u32, files: State<'_, LargeFiles>) -> Result<(), String> {
    let files = files.inner().clone();
    let LargeDocument::Disk(disk) = files.require(id)? else {
        return Err("The file is no longer open as disk-backed JSON.".into());
    };
    let worker = files.json_worker.clone().lock_owned().await;
    tauri::async_runtime::spawn_blocking(move || {
        let _worker = worker;
        files.finish_json(id, &disk)
    })
    .await
    .map_err(|_| "JSON indexing was interrupted.")?
}

#[tauri::command]
async fn index_xml(id: u32, files: State<'_, LargeFiles>) -> Result<bool, String> {
    let files = files.inner().clone();
    tauri::async_runtime::spawn_blocking(move || files.finish_xml(id))
        .await
        .map_err(|_| "XML indexing was interrupted.")?
}

#[tauri::command]
async fn xml_preview(source: String) -> Result<Vec<(usize, usize)>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if source.len() > MAX_BYTES {
            return Err("The draft exceeds the editable size limit.".into());
        }
        PagedXml::new(source, 16 * MAX_BYTES).draft_layout()
    })
    .await
    .map_err(|_| "XML preview was interrupted.")?
}

#[tauri::command]
async fn large_target(
    id: u32,
    position: usize,
    files: State<'_, LargeFiles>,
) -> Result<Option<muvuel_core::FindTarget>, String> {
    let document = files.require(id)?;
    tauri::async_runtime::spawn_blocking(move || match document {
        LargeDocument::Indexed(document) => Ok(document.target_at(position)),
        LargeDocument::Disk(disk) => {
            let Some(json) = disk.json.get() else {
                return Ok(None);
            };
            disk.reopen()?;
            let target = json
                .target_at(position as u64)
                .map_err(|error| error.to_string())?;
            disk.reopen()?;
            Ok(target)
        }
        _ => Ok(None),
    })
    .await
    .map_err(|_| "Locating the Structure value was interrupted.")?
}

#[tauri::command]
async fn large_page(
    id: u32,
    scope: u32,
    offset: usize,
    files: State<'_, LargeFiles>,
) -> Result<LargeInspection, String> {
    let document = files.require(id)?;
    if let LargeDocument::Disk(disk) = document {
        return tauri::async_runtime::spawn_blocking(move || {
            let json = disk
                .json
                .get()
                .ok_or("This file is open for text browsing and Find.")?;
            let page = json
                .page(disk.reopen()?, scope, offset)
                .map_err(|error| format!("Could not read Structure. {error}"))?;
            disk.reopen()?;
            Ok(LargeInspection::Page(page))
        })
        .await
        .map_err(|_| "Reading Structure was interrupted.")?;
    }
    let page = match &document {
        LargeDocument::Indexed(document) => document.page(scope, offset),
        LargeDocument::Xml(document) => document.page(scope, offset),
        _ => return Err("This file is open for text browsing and Find.".into()),
    };
    Ok(match page {
        Ok(page) => LargeInspection::Page(page),
        Err(diagnostic) => LargeInspection::Invalid {
            diagnostic: diagnostic.clone(),
        },
    })
}

#[tauri::command]
async fn large_breadcrumbs(
    id: u32,
    node: u32,
    files: State<'_, LargeFiles>,
) -> Result<Vec<muvuel_core::Breadcrumb>, String> {
    match files.require(id)? {
        LargeDocument::Indexed(document) => Ok(document.breadcrumbs(node)),
        LargeDocument::Xml(document) => Ok(document.breadcrumbs(node)),
        LargeDocument::Disk(disk) => tauri::async_runtime::spawn_blocking(move || {
            let json = disk
                .json
                .get()
                .ok_or("This file is open for text browsing and Find.")?;
            let result = json
                .breadcrumbs(disk.reopen()?, node)
                .map_err(|error| format!("Could not read Structure. {error}"))?;
            disk.reopen()?;
            Ok(result)
        })
        .await
        .map_err(|_| "Reading Structure was interrupted.")?,
        _ => Ok(Vec::new()),
    }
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
        LargeDocument::Xml(document) => {
            document.source_page(position, end, formatted.unwrap_or(false))
        }
        LargeDocument::Disk(file) | LargeDocument::PendingXml(file) => {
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
    let document = files.require(id)?;
    tauri::async_runtime::spawn_blocking(move || match document {
        LargeDocument::Xml(document) => document.prepare_format(),
        _ => document.indexed()?.prepare_format(),
    })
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
        save_export(&app, title, |output| document.write_formatted(output))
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
        save_export(&app, title, |output| {
            output
                .write_all(source.as_bytes())
                .map_err(|_| "Could not write the export.".into())
        })
    })
    .await
    .map_err(|_| "Export was interrupted.".to_string())?
}

fn save_export(
    app: &AppHandle,
    title: String,
    write: impl FnOnce(&mut BufWriter<&mut File>) -> Result<(), String>,
) -> Result<(), String> {
    save_export_checked(app, title, write, || false).map(|_| ())
}

fn save_export_checked(
    app: &AppHandle,
    title: String,
    write: impl FnOnce(&mut BufWriter<&mut File>) -> Result<(), String>,
    cancelled: impl Fn() -> bool,
) -> Result<bool, String> {
    #[cfg(debug_assertions)]
    if benchmark_fixture().is_some()
        && let Some(directory) = std::env::var_os("MUVUEL_TEST_DATA_DIR")
        && matches!(
            title.as_str(),
            "matching-records.json"
                | "matching-records.xml"
                | "matching-records.csv"
                | "matching-records.xlsx"
        )
    {
        return write_export_file(PathBuf::from(directory).join(title), write, cancelled)
            .map(|_| true);
    }
    let (label, extension) = match title
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .as_deref()
    {
        Some("xml") => ("XML", "xml"),
        Some("csv") => ("CSV", "csv"),
        Some("xlsx") => ("Excel Workbook", "xlsx"),
        _ => ("JSON", "json"),
    };
    let Some(file) = app
        .dialog()
        .file()
        .add_filter(label, &[extension])
        .set_file_name(title)
        .blocking_save_file()
    else {
        return Ok(false);
    };
    let path = file.into_path().map_err(|_| "Choose a local file.")?;
    write_export_file(path, write, cancelled).map(|_| true)
}

fn write_export_file(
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
        assert!(
            files
                .insert(1, &reference, opened, PayloadFormat::Json)
                .unwrap()
        );
        let LargeDocument::Disk(source) = files.require(1).unwrap() else {
            panic!("file was buffered")
        };
        let page = serde_json::to_value(source.page(tail as usize, None).unwrap()).unwrap();
        assert_eq!(page["text"], "[42]");
        assert_eq!(files.remaining().unwrap(), OPEN_BUDGET);
    }

    #[test]
    fn opens_dense_json_with_a_temporary_structure_index() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(b"[").unwrap();
        let row = br#"{"repeat":0,"repeat":{"unicode":"\uD83D\uDE80"},"num":-2.50e+3},"#;
        for _ in 0..1410 {
            file.write_all(row).unwrap();
        }
        file.write_all(b"null]").unwrap();
        file.flush().unwrap();
        let files = LargeFiles::default();
        // Exercise the same backing document selected when the in-memory budget is exhausted.
        let (reference, opened) = FileReference::open(file.path()).unwrap();
        let disk = Arc::new(DiskSource::new(reference.clone(), opened).unwrap());
        files
            .documents
            .lock()
            .unwrap()
            .insert(1, LargeDocument::Disk(disk.clone()));
        assert!(files.require(1).unwrap().disk_only());
        files.finish_json(1, &disk).unwrap();
        assert!(matches!(
            files.require(1).unwrap().mode(),
            LargeMode::DiskStructure
        ));

        let index = disk.json.get().unwrap();
        let page = serde_json::to_value(index.page(reference.reopen().unwrap(), 0, 1402).unwrap())
            .unwrap();
        assert_eq!(page["scope"]["children"], 1411);
        assert_eq!(page["offset"], 1400);
        assert_eq!(page["rows"][2]["label"], "1402");
        let row_id = page["rows"][2]["id"].as_u64().unwrap() as u32;
        let page =
            serde_json::to_value(index.page(reference.reopen().unwrap(), row_id, 0).unwrap())
                .unwrap();
        assert_eq!(page["parent"], 0);
        assert_eq!(page["parentOffset"], 1402);
        assert_eq!(page["rows"][0]["label"], "repeat");
        assert_eq!(page["rows"][1]["label"], "repeat");
        assert_eq!(page["rows"][2]["preview"], "-2.50e+3");
        let span = page["rows"][2]["start"].as_u64().unwrap() as usize;
        let text = serde_json::to_value(disk.page(span, Some(span + 4)).unwrap()).unwrap();
        let anchor = text["anchor"].as_u64().unwrap() as usize;
        assert_eq!(text["start"].as_u64().unwrap() as usize + anchor, span);
        assert_eq!(&text["text"].as_str().unwrap()[anchor..anchor + 4], "\"num");
        let breadcrumb = serde_json::to_value(
            index
                .breadcrumbs(reference.reopen().unwrap(), row_id)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(breadcrumb[1]["label"], "1402");
        file.write_all(b" ").unwrap();
        assert!(reference.reopen().is_err());
    }

    #[test]
    fn disk_index_rejects_invalid_input_and_cancels() {
        let build = |source: &[u8], cancel| {
            DiskJson::build(
                source,
                tempfile::tempfile().unwrap(),
                tempfile::tempfile().unwrap(),
                || cancel,
            )
            .err()
            .unwrap()
        };
        for invalid in [
            &b"[1,]"[..],
            br#"{"a" 1}"#,
            br#"{"a":01}"#,
            br#""\uD800""#,
            &[b'"', 0xff, b'"'],
            b"true false",
        ] {
            assert!(!build(invalid, false).message.is_empty());
        }
        assert!(build(b"[1]", true).message.contains("cancelled"));
    }

    #[test]
    fn keeps_an_xml_file_over_the_budget_on_disk() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(b"<root>\n").unwrap();
        file.as_file().set_len(148 * 1024 * 1024).unwrap();
        let files = LargeFiles::default();
        let (reference, opened) = FileReference::open(file.path()).unwrap();
        assert!(
            files
                .insert(1, &reference, opened, PayloadFormat::Xml)
                .unwrap()
        );
        assert!(files.finish_xml(1).unwrap());
        let LargeDocument::PendingXml(source) = files.require(1).unwrap() else {
            panic!("XML file was buffered");
        };
        let page = serde_json::to_value(source.page(0, None).unwrap()).unwrap();
        assert!(page["text"].as_str().unwrap().starts_with("<root>\n"));
        assert_eq!(files.remaining().unwrap(), OPEN_BUDGET);
    }

    #[test]
    fn failed_and_cancelled_exports_preserve_the_destination() {
        let folder = tempfile::tempdir().unwrap();
        let destination = folder.path().join("result.json");
        std::fs::write(&destination, "old").unwrap();
        assert!(
            write_export_file(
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
        assert!(write_export_file(destination.clone(), write, || true).is_err());
        assert_eq!(std::fs::read_to_string(&destination).unwrap(), "old");
        write_export_file(destination.clone(), write, || false).unwrap();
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
    #[cfg(target_os = "macos")]
    let builder = builder.menu(about::menu).on_menu_event(about::handle_event);
    #[cfg(debug_assertions)]
    let builder = if benchmark_fixture().is_some()
        && matches!(
            std::env::var("MUVUEL_MAP_TEST").as_deref(),
            Ok("smoke" | "restore" | "benchmark")
        ) {
        // The restored map can mount before the smoke script starts observing it.
        builder.append_invoke_initialization_script(
            "\nObject.defineProperty(navigator, 'onLine', { configurable: true, value: false });\n",
        )
    } else {
        builder
    };
    #[cfg(debug_assertions)]
    let builder = builder.on_page_load(|webview, payload| {
        if payload.event() == PageLoadEvent::Finished && benchmark_fixture().is_some() {
            let script = if let Some(map_mode) = std::env::var_os("MUVUEL_MAP_TEST") {
                let mode = serde_json::to_string(&map_mode.to_string_lossy()).expect("Map test mode");
                format!("import('/tests/desktop-map.js?' + encodeURIComponent({mode}))")
            } else if std::env::var_os("MUVUEL_SMOKE_RESTORE").is_some() {
                "import('/tests/desktop-navigation.js?restore')".into()
            } else if std::env::var_os("MUVUEL_SMOKE").is_some() {
                let disk_xml = benchmark_fixture()
                    .expect("smoke fixture path")
                    .with_file_name("disk-only.xml");
                let path = serde_json::to_string(&disk_xml).expect("UTF-8 smoke fixture path");
                format!(
                    "import('/tests/desktop-navigation.js?smoke&diskXml=' + encodeURIComponent({path}))"
                )
            } else if std::env::var_os("MUVUEL_BENCH_ANALYSIS").is_some() {
                if tauri::is_dev() {
                    "import('/tests/desktop-navigation.js?analysis')".into()
                } else {
                    "import('/tests/desktop-navigation.js?analysis&packaged')".into()
                }
            } else {
                "import('/tests/desktop-navigation.js')".into()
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
            app.manage(coordinate_map::MapJobs::default());
            #[cfg(debug_assertions)]
            if benchmark_fixture().is_some() {
                if std::env::var_os("MUVUEL_SMOKE").is_some()
                    && let Some(window) = app.get_webview_window("main")
                {
                    let size = if std::env::var_os("MUVUEL_SMOKE_RESTORE").is_some() {
                        tauri::LogicalSize::new(700, 710)
                    } else {
                        tauri::LogicalSize::new(1240, 820)
                    };
                    window.set_size(size)?;
                    window.center()?;
                }
                let handle = app.handle().clone();
                app.listen("desktop-smoke", move |event| {
                    println!("DESKTOP_SMOKE {}", event.payload());
                    if event.payload() != "true" {
                        handle.exit(1);
                    } else if let Some(window) = handle.get_webview_window("main") {
                        let _ = window.close();
                    }
                });
                app.listen("map-benchmark-phase", |event| {
                    println!("MAP_BENCHMARK_PHASE {}", event.payload());
                });
                app.listen("navigation-benchmark-ready", |_| {
                    println!("NAVIGATION_BENCHMARK_READY");
                });
                let handle = app.handle().clone();
                app.listen("navigation-benchmark", move |event| {
                    println!("NAVIGATION_BENCHMARK {}", event.payload());
                    if std::env::var_os("MUVUEL_BENCH_EXIT").is_some() {
                        let failed = serde_json::from_str::<serde_json::Value>(event.payload())
                            .map_or(true, |report| report.get("error").is_some());
                        handle.exit(i32::from(failed));
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            inspect,
            open_file,
            paste_large,
            import_xlsx,
            restore_large,
            index_xml,
            index_json,
            xml_preview,
            large_page,
            large_target,
            large_breadcrumbs,
            large_source,
            copy_source_folds,
            prepare_format,
            close_large,
            format_draft,
            export_formatted,
            export_draft,
            analysis::find_in_document,
            analysis::find_context,
            analysis::cancel_analysis,
            coordinate_map::coordinate_map_availability,
            coordinate_map::extract_coordinate_map,
            coordinate_map::cancel_coordinate_map,
            analysis::query_records,
            analysis::record_page,
            analysis::locate_record,
            analysis::release_table,
            analysis::copy_records,
            analysis::export_records,
            load_session,
            save_session
        ])
        .run(tauri::generate_context!())
        .expect("could not start Muvuel");
}
