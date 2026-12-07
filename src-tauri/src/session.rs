use crate::FileReference;
use muvuel_core::MAX_BYTES;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, DirBuilder},
    io::Write,
    path::PathBuf,
};

#[derive(Clone)]
pub struct Store(PathBuf);

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    active_id: u32,
    tabs: Vec<Tab>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Tab {
    id: u32,
    title: String,
    source: String,
    #[serde(default)]
    format: muvuel_core::PayloadFormat,
    #[serde(default)]
    format_explicit: bool,
    view: View,
    expanded: Vec<usize>,
    selected: Option<usize>,
    #[serde(default)]
    cursor: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    large: Option<FileReference>,
    #[serde(default)]
    scope: u32,
    #[serde(default)]
    page: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scroll_row: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scroll_byte: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    find: Option<muvuel_core::FindOptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    table: Option<TableState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    map: Option<crate::coordinate_map::MapSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    primary: Option<DocumentView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    graph: Option<GraphState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    navigation: Option<Navigation>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum DocumentView {
    Source,
    Tree,
    Records,
    Graph,
}

#[derive(Deserialize, Serialize)]
struct GraphState {
    root: u32,
    offsets: std::collections::BTreeMap<u32, usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scroll: Option<f64>,
}

#[derive(Deserialize, Serialize)]
struct Navigation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    location: Option<Location>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scroll: Option<ViewScroll>,
}

#[derive(Deserialize, Serialize)]
struct Location {
    start: usize,
    end: usize,
    seen: Vec<DocumentView>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ViewScroll {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tree: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_range: Option<[usize; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    records: Option<RecordScroll>,
}

#[derive(Deserialize, Serialize)]
struct RecordScroll {
    key: String,
    row: usize,
}

#[derive(Deserialize, Serialize)]
struct TableState {
    open: bool,
    query: muvuel_core::TableQuery,
    named: Vec<SavedQuery>,
}

#[derive(Deserialize, Serialize)]
struct SavedQuery {
    name: String,
    query: muvuel_core::TableQuery,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum View {
    Source,
    Split,
    Tree,
}

impl Store {
    pub fn new(directory: PathBuf) -> Self {
        Self(directory)
    }

    fn connect(&self) -> Result<Connection, String> {
        let mut directory = DirBuilder::new();
        directory.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            directory.mode(0o700);
        }
        directory
            .create(&self.0)
            .map_err(|_| "Could not access the local workspace folder.")?;
        Connection::open(self.0.join("session.sqlite3"))
            .map_err(|_| "Could not open the local workspace database.".into())
    }

    pub fn load(&self) -> Result<Option<Workspace>, String> {
        if !self
            .0
            .join("session.sqlite3")
            .try_exists()
            .map_err(|_| "Could not access the local workspace database.")?
        {
            return Ok(None);
        }
        let connection = self.connect()?;
        match schema_version(&connection)? {
            0 => return Ok(None),
            1 => {}
            _ => return Err("This workspace uses a newer storage format.".into()),
        }
        let bytes = connection
            .query_row("SELECT data FROM workspace WHERE id = 1", [], |row| {
                row.get::<_, Vec<u8>>(0)
            })
            .optional()
            .map_err(|_| "Could not read the last saved session.")?;
        bytes
            .map(|data| {
                serde_json::from_slice(&data)
                    .map_err(|_| "The last saved session is unreadable.".into())
            })
            .transpose()
    }

    pub fn large_file(&self, id: u32) -> Result<FileReference, String> {
        self.load()?
            .and_then(|workspace| workspace.tabs.into_iter().find(|tab| tab.id == id))
            .and_then(|tab| tab.large)
            .ok_or_else(|| "This file is unavailable in the saved session.".into())
    }

    pub fn keep_paste(&self, source: &str) -> Result<FileReference, String> {
        let directory = self.0.join("pastes");
        let failed = |_| "Could not save the read-only paste locally.";
        fs::create_dir_all(&directory).map_err(failed)?;
        let mut file = tempfile::Builder::new()
            .prefix("paste-")
            .suffix(".json")
            .tempfile_in(directory)
            .map_err(failed)?;
        file.write_all(source.as_bytes()).map_err(failed)?;
        file.as_file().sync_all().map_err(failed)?;
        let modified = file.as_file().metadata().map_err(failed)?.modified().ok();
        let (_, path) = file
            .keep()
            .map_err(|_| "Could not keep the read-only paste locally.")?;
        Ok(FileReference {
            path,
            bytes: source.len() as u64,
            modified,
        })
    }

    pub fn reopen(&self) -> Result<Option<Workspace>, String> {
        let workspace = self.load()?;
        // shortcut: discard unreferenced paste snapshots on restart so autosave never races a paste.
        if let Ok(files) = fs::read_dir(self.0.join("pastes")) {
            for file in files.flatten() {
                let path = file.path();
                let retained = workspace.as_ref().is_some_and(|workspace| {
                    workspace
                        .tabs
                        .iter()
                        .any(|tab| tab.large.as_ref().is_some_and(|large| large.path == path))
                });
                if !retained
                    && file
                        .file_name()
                        .to_str()
                        .is_some_and(|name| name.starts_with("paste-") && name.ends_with(".json"))
                {
                    let _ = fs::remove_file(path);
                }
            }
        }
        Ok(workspace)
    }

    pub fn save(&self, workspace: Workspace) -> Result<(), String> {
        if workspace.tabs.len() > 12
            || workspace
                .tabs
                .iter()
                .any(|tab| tab.source.len() > MAX_BYTES || tab.expanded.len() > 10_000)
        {
            return Err("The workspace exceeds the preview storage limits.".into());
        }
        let data = serde_json::to_vec(&workspace).map_err(|_| "Could not encode the session.")?;
        let mut connection = self.connect()?;
        let failed = |_| "Could not save the session. Export any unsaved drafts and retry.";
        let transaction = connection.transaction().map_err(failed)?;
        match schema_version(&transaction)? {
            0 => transaction.execute_batch(
                "CREATE TABLE workspace (id INTEGER PRIMARY KEY CHECK (id = 1), data BLOB NOT NULL);
                 PRAGMA user_version = 1;",
            ).map_err(failed)?,
            1 => {}
            _ => return Err("This workspace uses a newer storage format.".into()),
        }
        transaction.execute(
            "INSERT INTO workspace(id, data) VALUES (1, ?1) ON CONFLICT(id) DO UPDATE SET data=excluded.data",
            params![data],
        ).map_err(failed)?;
        transaction.commit().map_err(failed)?;
        Ok(())
    }
}

fn schema_version(connection: &Connection) -> Result<i64, String> {
    connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|_| "Could not read the workspace storage version.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopens_invalid_drafts_and_keeps_the_preceding_commit_on_failure() {
        let directory = std::env::temp_dir().join(format!("muvuel-test-{}", std::process::id()));
        let store = Store::new(directory.clone());
        let workspace = serde_json::from_value(serde_json::json!({
            "activeId": 7, "tabs": [{ "id": 7, "title": "Draft", "source": "{", "view": "split",
            "expanded": [0], "selected": 0, "cursor": 1, "primary": "graph",
            "graph": { "root": 0, "offsets": { "0": 20 }, "scroll": 220.5 },
            "navigation": { "location": { "start": 0, "end": 1, "seen": ["source", "graph"] },
              "scroll": { "sourceRange": [0, 1], "tree": 150 } } }]
        }))
        .unwrap();
        store.save(workspace).unwrap();
        let restored = Store::new(directory.clone()).load().unwrap().unwrap();
        assert_eq!(restored.active_id, 7);
        assert_eq!(restored.tabs[0].source, "{");
        assert!(matches!(
            restored.tabs[0].primary,
            Some(DocumentView::Graph)
        ));
        assert_eq!(restored.tabs[0].graph.as_ref().unwrap().offsets[&0], 20);
        let navigation = restored.tabs[0].navigation.as_ref().unwrap();
        assert_eq!(
            navigation.scroll.as_ref().unwrap().source_range,
            Some([0, 1])
        );
        assert_eq!(navigation.location.as_ref().unwrap().seen.len(), 2);
        let mut oversized = restored;
        oversized.tabs[0].source = "x".repeat(MAX_BYTES + 1);
        assert!(store.save(oversized).is_err());
        assert_eq!(store.load().unwrap().unwrap().tabs[0].source, "{");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn keeps_saved_large_pastes_and_prunes_abandoned_snapshots() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path().to_owned());
        let source = format!(r#""{}""#, "x".repeat(MAX_BYTES));
        let saved = store.keep_paste(&source).unwrap();
        let abandoned = store.keep_paste("null").unwrap();
        let workspace = serde_json::from_value(serde_json::json!({
            "activeId": 7, "tabs": [{ "id": 7, "title": "Pasted JSON", "source": "", "view": "tree",
            "expanded": [], "selected": null, "cursor": 8192, "scope": 1, "page": 200, "large": saved }]
        }))
        .unwrap();
        store.save(workspace).unwrap();
        let reopened = store.reopen().unwrap().unwrap();
        assert_eq!(reopened.tabs[0].page, 200);
        assert_eq!(reopened.tabs[0].cursor, 8192);
        let reference = store.large_file(7).unwrap();
        let restored = reference
            .read_all(&mut reference.reopen().unwrap())
            .unwrap();
        assert_eq!(restored, source);
        assert!(!abandoned.path.exists());
        fs::write(&reference.path, "null").unwrap();
        assert!(reference.reopen().is_err());
    }
}
