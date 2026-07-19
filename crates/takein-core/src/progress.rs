//! Progress reporting: parsers push events through a channel; the app layer
//! forwards them to the UI, the CLI prints them.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub stage: String,
    pub archive: String,
    pub done: u64,
    pub total: u64,
    pub note: String,
}

#[derive(Clone)]
pub struct Reporter {
    tx: Option<crossbeam_channel::Sender<Progress>>,
}

impl Reporter {
    pub fn new(tx: crossbeam_channel::Sender<Progress>) -> Self {
        Self { tx: Some(tx) }
    }

    pub fn silent() -> Self {
        Self { tx: None }
    }

    pub fn send(&self, stage: &str, archive: &str, done: u64, total: u64, note: &str) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Progress {
                stage: stage.to_string(),
                archive: archive.to_string(),
                done,
                total,
                note: note.to_string(),
            });
        }
    }
}
