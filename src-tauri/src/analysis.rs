use crate::{LargeDocument, LargeFiles, save_json_checked};
use muvuel_core::{
    FindOptions, FindResult, MAX_BYTES, PagedJson, RecordPage, RecordResult, TableQuery,
};
use std::io::{Read, Seek, SeekFrom};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use tauri::{AppHandle, State, async_runtime};

type OpenTable = (u32, u64, Arc<RecordResult>);

#[derive(Default, Clone)]
pub(crate) struct Jobs {
    latest: Arc<AtomicU64>,
    worker: Arc<async_runtime::Mutex<()>>,
    table: Arc<Mutex<Option<OpenTable>>>,
}

impl Jobs {
    fn table(&self, id: u32, token: u64) -> Result<Arc<RecordResult>, String> {
        let table = self
            .table
            .lock()
            .map_err(|_| "Could not access the records table.")?;
        table
            .as_ref()
            .filter(|(owner, job, _)| *owner == id && *job == token)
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
    if let Ok(mut cached) = jobs.table.lock()
        && cached.as_ref().is_some_and(|(_, token, _)| *token == job)
    {
        *cached = None;
    }
}

#[tauri::command]
pub(crate) async fn find_in_document(
    id: u32,
    job: u64,
    source: Option<String>,
    options: FindOptions,
    from: Option<usize>,
    files: State<'_, LargeFiles>,
    jobs: State<'_, Jobs>,
) -> Result<FindResult, String> {
    let document = source.is_none().then(|| files.get(id)).flatten();
    let from = from.unwrap_or(0);
    jobs.run(job, move |cancelled| match source {
        Some(source) => muvuel_core::find_draft_from(source, &options, from, cancelled),
        None => match document.ok_or("The file has not finished loading.")? {
            LargeDocument::Indexed(document) => document.find_from(&options, from, cancelled),
            LargeDocument::Disk(source) => {
                let reference = &source.reference;
                let mut file = reference.reopen()?;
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
                Ok(result)
            }
        },
    })
    .await
}

#[tauri::command]
pub(crate) async fn query_records(
    id: u32,
    job: u64,
    source: Option<String>,
    query: TableQuery,
    files: State<'_, LargeFiles>,
    jobs: State<'_, Jobs>,
) -> Result<RecordPage, String> {
    let retained = source.is_none().then(|| files.get(id)).flatten();
    let cache = jobs.table.clone();
    jobs.run(job, move |cancelled| {
        let editor = source.is_some();
        let document = match source {
            Some(source) if source.len() <= MAX_BYTES => Arc::new(PagedJson::new(source)),
            Some(_) => return Err("This draft exceeds the editable size limit.".into()),
            None => retained
                .ok_or("The file has not finished loading.")?
                .indexed()?,
        };
        let result = Arc::new(RecordResult::build(document, &query, editor, cancelled)?);
        let page = result.page(0);
        let mut cached = cache
            .lock()
            .map_err(|_| "Could not access the records table.")?;
        if cancelled() {
            return Err("Analysis cancelled.".into());
        }
        *cached = Some((id, job, result));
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
pub(crate) fn release_table(id: u32, token: u64, jobs: State<'_, Jobs>) {
    if let Ok(mut cached) = jobs.table.lock()
        && cached
            .as_ref()
            .is_some_and(|(owner, job, _)| *owner == id && *job == token)
    {
        *cached = None;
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
        table.write_json(&mut output, MAX_BYTES, cancelled)?;
        String::from_utf8(output).map_err(|_| "Could not read the resulting JSON.".into())
    })
    .await
}

#[tauri::command]
pub(crate) async fn export_records(
    app: AppHandle,
    id: u32,
    job: u64,
    token: u64,
    jobs: State<'_, Jobs>,
) -> Result<(), String> {
    let table = jobs.table(id, token)?;
    jobs.run(job, move |cancelled| {
        save_json_checked(
            &app,
            "matching-records.json".into(),
            |output| table.write_json(output, usize::MAX, cancelled),
            cancelled,
        )
    })
    .await
}
