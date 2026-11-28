//! Acknowledging a disk write must not acknowledge edits made after it started.
use std::path::PathBuf;

#[derive(Default)]
pub(crate) struct Saving {
    pub dirty: bool,
    pub revision: u64,
    saved_revision: u64,
    pending: Option<(u64, u64)>,
    sequence: u64,
    pub output: Option<PathBuf>,
}

impl Saving {
    pub fn changed(&mut self) {
        self.revision += 1;
        self.dirty = true;
    }

    pub fn begin(&mut self, output: Option<PathBuf>) -> (u64, u64) {
        self.sequence += 1;
        self.pending = Some((self.revision, self.sequence));
        self.output = output;
        (self.revision, self.sequence)
    }

    pub fn current_pending(&self) -> bool {
        self.pending.is_some_and(|(revision, _)| revision == self.revision)
    }

    pub fn finish(&mut self, revision: u64, sequence: u64, success: bool) -> bool {
        let current = self.pending == Some((revision, sequence));
        if current {
            self.pending = None;
            self.output = None;
        }
        if success {
            self.saved_revision = self.saved_revision.max(revision);
            self.dirty = self.revision != self.saved_revision;
        } else {
            self.dirty = true;
        }
        current
    }
}

