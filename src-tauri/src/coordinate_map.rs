use crate::{LargeDocument, LargeFiles};
use muvuel_core::{CoordinateMap, MAX_BYTES, MapAvailability, MapMapping, PagedJson};
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use tauri::{State, async_runtime};

#[derive(Default, Clone)]
pub(crate) struct MapJobs {
    latest: Arc<AtomicU64>,
    worker: Arc<async_runtime::Mutex<()>>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MapSettings {
    pub open: bool,
    pub scope: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub mapping: Option<MapMapping>,
    pub viewport: Option<[f64; 3]>,
}

#[tauri::command]
pub(crate) fn cancel_coordinate_map(job: u64, jobs: State<'_, MapJobs>) {
    jobs.latest.fetch_max(job.saturating_add(1), Relaxed);
}

#[tauri::command]
pub(crate) async fn coordinate_map_availability(
    id: u32,
    scope: u32,
    files: State<'_, LargeFiles>,
) -> Result<MapAvailability, String> {
    let document = files.require(id)?;
    async_runtime::spawn_blocking(move || match document {
        LargeDocument::Indexed(doc) => Ok(doc.map_availability(scope)),
        LargeDocument::Disk(disk) => {
            let index = disk
                .json
                .get()
                .ok_or("The Structure index is still loading.")?;
            Ok(index.map_availability(disk.reopen()?, scope))
        }
        _ => Ok(MapAvailability::default()),
    })
    .await
    .map_err(|_| "Map availability was interrupted.".to_string())?
}

#[tauri::command]
pub(crate) async fn extract_coordinate_map(
    id: u32,
    job: u64,
    source: Option<String>,
    scope: u32,
    mapping: Option<MapMapping>,
    files: State<'_, LargeFiles>,
    jobs: State<'_, MapJobs>,
) -> Result<CoordinateMap, String> {
    jobs.latest.fetch_max(job, Relaxed);
    let jobs = jobs.inner().clone();
    let document = if source.is_none() {
        Some(files.require(id)?)
    } else {
        None
    };
    let worker = jobs.worker.lock_owned().await;
    let cancelled = move || jobs.latest.load(Relaxed) != job;
    if cancelled() {
        return Err("Map extraction cancelled.".into());
    }
    async_runtime::spawn_blocking(move || {
        let _worker = worker;
        let mapping = mapping.as_ref();
        if let Some(source) = source {
            if source.len() > MAX_BYTES {
                return Err("The draft exceeds the editable size limit.".into());
            }
            return PagedJson::new(source).coordinate_map(scope, mapping, true, &cancelled);
        }
        match document {
            Some(LargeDocument::Indexed(doc)) => {
                doc.coordinate_map(scope, mapping, false, &cancelled)
            }
            Some(LargeDocument::Disk(disk)) => {
                let index = disk
                    .json
                    .get()
                    .ok_or("The Structure index is still loading.")?;
                let result = index.coordinate_map(disk.reopen()?, scope, mapping, &cancelled)?;
                disk.reopen()?;
                Ok(result)
            }
            _ => Err("Select an indexed JSON value to open the map.".into()),
        }
    })
    .await
    .map_err(|_| "Map extraction was interrupted.".to_string())?
}
