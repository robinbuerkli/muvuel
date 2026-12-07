mod tabular_export;

use crate::{LargeDocument, LargeFiles, save_export_checked};
use muvuel_core::{
    FIND_CONTEXT_MATCH, FIND_CONTEXT_RADIUS, FindContext, FindContextRequest, FindOptions,
    FindResult, MAX_BYTES, PagedJson, PagedXml, PayloadFormat, RecordLocation, RecordPage,
    RecordResult, TableQuery, XmlRecordResult,
};
use std::borrow::Cow;
use std::io::{Read, Seek, SeekFrom};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use tauri::{AppHandle, State, async_runtime};

type OpenTable = (u32, u64, Arc<TableResult>);

enum TableResult {
    Json(RecordResult),
    Xml(XmlRecordResult),
}

impl TableResult {
    fn page(&self, offset: usize) -> RecordPage {
        match self {
            Self::Json(table) => table.page(offset),
            Self::Xml(table) => table.page(offset),
        }
    }

    fn write(
        &self,
        output: impl std::io::Write,
        budget: usize,
        cancelled: impl Fn() -> bool,
    ) -> Result<(), String> {
        match self {
            Self::Json(table) => table.write_json(output, budget, cancelled),
            Self::Xml(table) => table.write_xml(output, budget, cancelled),
        }
    }

    fn visit_table(
        &self,
        visit: impl FnMut(&[Cow<'_, str>]) -> Result<(), String>,
        cancelled: impl Fn() -> bool,
    ) -> Result<(), String> {
        match self {
            Self::Json(table) => table.visit_table(visit, cancelled),
            Self::Xml(table) => table.visit_table(visit, cancelled),
        }
    }
}

#[derive(Default, Clone)]
pub(crate) struct Jobs {
    latest: Arc<AtomicU64>,
    worker: Arc<async_runtime::Mutex<()>>,
    table: Arc<Mutex<Vec<OpenTable>>>,
}

impl Jobs {
    fn table(&self, id: u32, token: u64) -> Result<Arc<TableResult>, String> {
        let table = self
            .table
            .lock()
            .map_err(|_| "Could not access the records table.")?;
        table
            .iter()
            .find(|(owner, job, _)| *owner == id && *job == token)
            .map(|(_, _, table)| table.clone())
            .ok_or_else(|| "Run the table query again.".into())
    }

    async fn run<T: Send + 'static>(
        &self,
        job: u64,
        run: impl FnOnce(&dyn Fn() -> bool) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let worker = self
            .worker
            .clone()
            .try_lock_owned()
            .map_err(|_| "Wait for the previous analysis job to finish.")?;
        self.latest.fetch_max(job, Relaxed);
        let latest = self.latest.clone();
        async_runtime::spawn_blocking(move || {
            let _worker = worker;
            let cancelled = || latest.load(Relaxed) != job;
            if cancelled() {
                return Err("Analysis cancelled.".into());
            }
            run(&cancelled)
        })
        .await
        .map_err(|_| "Analysis was interrupted.".to_string())?
    }
}

#[tauri::command]
pub(crate) fn cancel_analysis(job: u64, jobs: State<'_, Jobs>) {
    jobs.latest.fetch_max(job.saturating_add(1), Relaxed);
    if let Ok(mut cached) = jobs.table.lock() {
        cached.retain(|(_, token, _)| *token != job);
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct AnalysisDocument {
    source: Option<String>,
    format: Option<PayloadFormat>,
}

#[tauri::command]
pub(crate) async fn find_in_document(
    id: u32,
    job: u64,
    document: AnalysisDocument,
    options: FindOptions,
    from: Option<usize>,
    files: State<'_, LargeFiles>,
    jobs: State<'_, Jobs>,
) -> Result<FindResult, String> {
    let AnalysisDocument { source, format } = document;
    let document = source.is_none().then(|| files.get(id)).flatten();
    let from = from.unwrap_or(0);
    jobs.run(job, move |cancelled| match source {
        Some(source) if format == Some(PayloadFormat::Xml) => {
            if source.len() > MAX_BYTES {
                return Err("The draft exceeds the editable size limit.".into());
            }
            PagedXml::new(source, 16 * MAX_BYTES).find_from(&options, from, cancelled, true)
        }
        Some(source) => muvuel_core::find_draft_from(source, &options, from, cancelled),
        None => match document.ok_or("The file has not finished loading.")? {
            LargeDocument::Indexed(document) => document.find_from(&options, from, cancelled),
            LargeDocument::Xml(document) => document.find_from(&options, from, cancelled, false),
            LargeDocument::Disk(source) | LargeDocument::PendingXml(source) => {
                let reference = &source.reference;
                let mut file = source.reopen()?;
                let from = (from as u64).min(reference.bytes);
                file.seek(SeekFrom::Start(from))
                    .map_err(|_| "Could not seek to the Find position.")?;
                let result = muvuel_core::find_text(
                    (&mut file).take(reference.bytes - from),
                    &options,
                    from as usize,
                    cancelled,
                )?;
                reference.unchanged(&file)?;
                source.reopen()?;
                Ok(result)
            }
        },
    })
    .await
}

#[tauri::command]
pub(crate) async fn find_context(
    id: u32,
    hits: Vec<FindContextRequest>,
    files: State<'_, LargeFiles>,
) -> Result<Vec<FindContext>, String> {
    if hits.len() > 32 {
        return Err("Too many Find snippets requested.".into());
    }
    let document = files.require(id)?;
    async_runtime::spawn_blocking(move || match document {
        LargeDocument::Indexed(doc) => Ok(hits.iter().map(|hit| doc.find_context(hit)).collect()),
        LargeDocument::Xml(doc) => Ok(hits.iter().map(|hit| doc.find_context(hit)).collect()),
        LargeDocument::Disk(disk) | LargeDocument::PendingXml(disk) => {
            let reference = &disk.reference;
            let len = reference.bytes as usize;
            let mut file = disk.reopen()?;
            let mut snippets = Vec::with_capacity(hits.len());
            for hit in hits {
                let [start, end] = hit.range;
                if start > end || end > len {
                    return Err("The Find position is outside the file.".into());
                }
                let left = start.saturating_sub(FIND_CONTEXT_RADIUS + 3);
                let right = end
                    .min(start.saturating_add(FIND_CONTEXT_MATCH))
                    .saturating_add(FIND_CONTEXT_RADIUS + 6)
                    .min(len);
                let mut bytes = vec![0; right - left];
                file.seek(SeekFrom::Start(left as u64))
                    .and_then(|_| file.read_exact(&mut bytes))
                    .map_err(|_| "Could not read the Find snippet.")?;
                let prefix = bytes
                    .iter()
                    .take_while(|&&byte| byte & 0xc0 == 0x80)
                    .count();
                if prefix > 3 || (left == 0 && prefix != 0) {
                    return Err("The Find snippet contains invalid UTF-8.".into());
                }
                let text = match std::str::from_utf8(&bytes[prefix..]) {
                    Ok(text) => text,
                    Err(error) if error.error_len().is_none() && right < len => {
                        std::str::from_utf8(&bytes[prefix..prefix + error.valid_up_to()])
                            .expect("valid UTF-8 prefix")
                    }
                    Err(_) => return Err("The Find snippet contains invalid UTF-8.".into()),
                };
                let base = left + prefix;
                snippets.push(FindContext::new(text, [start - base, end - base], None));
            }
            reference.unchanged(&file)?;
            disk.reopen()?;
            Ok(snippets)
        }
    })
    .await
    .map_err(|_| "Reading Find snippets was interrupted.".to_string())?
}

#[tauri::command]
pub(crate) async fn query_records(
    id: u32,
    job: u64,
    previous: Option<u64>,
    document: AnalysisDocument,
    query: TableQuery,
    files: State<'_, LargeFiles>,
    jobs: State<'_, Jobs>,
) -> Result<RecordPage, String> {
    let AnalysisDocument { source, format } = document;
    let retained = source.is_none().then(|| files.get(id)).flatten();
    let cache = jobs.table.clone();
    jobs.run(job, move |cancelled| {
        let editor = source.is_some();
        let result = Arc::new(match source {
            Some(source) if source.len() > MAX_BYTES => {
                return Err("This draft exceeds the editable size limit.".into());
            }
            Some(source) if format == Some(PayloadFormat::Xml) => {
                TableResult::Xml(XmlRecordResult::build(
                    Arc::new(PagedXml::new(source, 16 * MAX_BYTES)),
                    &query,
                    editor,
                    cancelled,
                )?)
            }
            Some(source) => TableResult::Json(RecordResult::build(
                Arc::new(PagedJson::new(source)),
                &query,
                editor,
                cancelled,
            )?),
            None => match retained.ok_or("The file has not finished loading.")? {
                LargeDocument::Xml(document) => {
                    TableResult::Xml(XmlRecordResult::build(document, &query, editor, cancelled)?)
                }
                document => TableResult::Json(RecordResult::build(
                    document.indexed()?,
                    &query,
                    editor,
                    cancelled,
                )?),
            },
        });
        let page = result.page(0);
        let mut cached = cache
            .lock()
            .map_err(|_| "Could not access the records table.")?;
        if cancelled() {
            return Err("Analysis cancelled.".into());
        }
        // Keep the displayed result pageable until the webview swaps in this page.
        cached.retain(|(owner, token, _)| *owner == id && Some(*token) == previous);
        cached.push((id, job, result));
        Ok(page)
    })
    .await
}

#[tauri::command]
pub(crate) async fn record_page(
    id: u32,
    token: u64,
    offset: usize,
    jobs: State<'_, Jobs>,
) -> Result<RecordPage, String> {
    let table = jobs.table(id, token)?;
    async_runtime::spawn_blocking(move || table.page(offset))
        .await
        .map_err(|_| "Reading the records page was interrupted.".into())
}

#[tauri::command]
pub(crate) async fn locate_record(
    id: u32,
    token: u64,
    position: usize,
    jobs: State<'_, Jobs>,
) -> Result<RecordLocation, String> {
    let table = jobs.table(id, token)?;
    async_runtime::spawn_blocking(move || match table.as_ref() {
        TableResult::Json(table) => table.locate(position),
        TableResult::Xml(_) => RecordLocation::Outside,
    })
    .await
    .map_err(|_| "Locating the record was interrupted.".into())
}

#[tauri::command]
pub(crate) fn release_table(id: u32, token: u64, jobs: State<'_, Jobs>) {
    if let Ok(mut cached) = jobs.table.lock() {
        cached.retain(|(owner, job, _)| *owner != id || *job != token);
    }
}

#[tauri::command]
pub(crate) async fn copy_records(
    id: u32,
    job: u64,
    token: u64,
    jobs: State<'_, Jobs>,
) -> Result<String, String> {
    let table = jobs.table(id, token)?;
    jobs.run(job, move |cancelled| {
        let mut output = Vec::new();
        table.write(&mut output, MAX_BYTES, cancelled)?;
        String::from_utf8(output).map_err(|_| "Could not read the resulting records.".into())
    })
    .await
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RecordsExport {
    Csv,
    Xlsx,
}

#[tauri::command]
pub(crate) async fn export_records(
    app: AppHandle,
    id: u32,
    job: u64,
    token: u64,
    format: Option<RecordsExport>,
    jobs: State<'_, Jobs>,
) -> Result<bool, String> {
    let table = jobs.table(id, token)?;
    jobs.run(job, move |cancelled| {
        let extension = match format {
            Some(RecordsExport::Csv) => "csv",
            Some(RecordsExport::Xlsx) => "xlsx",
            None if matches!(table.as_ref(), TableResult::Xml(_)) => "xml",
            None => "json",
        };
        save_export_checked(
            &app,
            format!("matching-records.{extension}"),
            |output| match format {
                Some(RecordsExport::Csv) => tabular_export::write_csv(&table, output, cancelled),
                Some(RecordsExport::Xlsx) => tabular_export::write_xlsx(&table, output, cancelled),
                None => table.write(output, usize::MAX, cancelled),
            },
            cancelled,
        )
    })
    .await
}
