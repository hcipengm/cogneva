//! A node-local, append-only outbox for facts that have not reached PostgreSQL.
//!
//! The platform's canonical fact stream is `cogneva_event`; an offline node does
//! not get a second ledger. It gets a transfer buffer: one JSONL line per
//! `EnvelopeFields`, written before the caller reports success. A relay later
//! replays those same envelopes through the existing event identity and task
//! ledger writers. The cursor is deliberately a separate file: the outbox stays
//! append-only, and replaying the same line after a crash is safe because the
//! database's `(writer, idempotency_key)` identity already makes it a no-op.

use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use cog_core::{EnvelopeFields, SFError, SFResult};

/// One local record. `seq` is local arrival order; it is not an event id.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OutboxRecord {
    pub seq: u64,
    pub envelope: EnvelopeFields,
}

/// What a reader saw when it asked for the local stream.
///
/// A missing file is `Unread`, never an empty successful snapshot. That is the
/// distinction a worker needs before it claims it has no queued work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutboxSnapshot {
    Unread {
        reason: String,
    },
    At {
        as_of_seq: u64,
        records: Vec<OutboxRecord>,
    },
}

/// Whether the relay's cursor exists. Without a cursor, even an empty file is
/// `unread`: nobody has proved that the canonical stream was consulted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutboxState {
    Unread,
    Ready,
}

impl OutboxState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unread => "unread",
            Self::Ready => "ready",
        }
    }
}

impl std::fmt::Display for OutboxState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The two readings a stop/relay decision needs: how much is here, and how much
/// of it has been acknowledged by the relay cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxStatus {
    pub state: OutboxState,
    pub depth: u64,
    pub as_of_seq: Option<u64>,
    pub last_replayed_seq: Option<u64>,
    pub lag: u64,
}

/// A directory with `outbox.jsonl` and the relay's `cursor` file.
#[derive(Debug, Clone)]
pub struct LocalOutbox {
    dir: PathBuf,
}

impl LocalOutbox {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn records_path(&self) -> PathBuf {
        self.dir.join("outbox.jsonl")
    }

    fn cursor_path(&self) -> PathBuf {
        self.dir.join("cursor")
    }

    fn ensure_dir(&self) -> SFResult<()> {
        fs::create_dir_all(&self.dir).map_err(|e| SFError::IO(e.to_string()))
    }

    /// Append one envelope and return the local sequence it received.
    ///
    /// `sync_data` is part of success: a writer that reports "queued" after a
    /// page-cache write loses the fact on an unclean host restart.
    pub fn append(&self, envelope: &EnvelopeFields) -> SFResult<OutboxRecord> {
        self.ensure_dir()?;
        let next = self.next_seq()?;
        let record = OutboxRecord {
            seq: next,
            envelope: envelope.clone(),
        };
        let line = serde_json::to_string(&record)? + "\n";
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.records_path())
            .map_err(|e| SFError::IO(e.to_string()))?;
        file.write_all(line.as_bytes())
            .map_err(|e| SFError::IO(e.to_string()))?;
        file.flush().map_err(|e| SFError::IO(e.to_string()))?;
        file.sync_data().map_err(|e| SFError::IO(e.to_string()))?;
        Ok(record)
    }

    fn next_seq(&self) -> SFResult<u64> {
        match self.read_snapshot()? {
            OutboxSnapshot::Unread { .. } => Ok(1),
            OutboxSnapshot::At { as_of_seq, .. } => Ok(as_of_seq.saturating_add(1)),
        }
    }

    /// Read the local file as one snapshot.
    pub fn read_snapshot(&self) -> SFResult<OutboxSnapshot> {
        let path = self.records_path();
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(OutboxSnapshot::Unread {
                    reason: format!("{} does not exist", path.display()),
                })
            }
            Err(error) => return Err(SFError::IO(error.to_string())),
        };
        let mut records = Vec::new();
        for line in BufReader::new(text.as_bytes()).lines() {
            let line = line.map_err(|e| SFError::IO(e.to_string()))?;
            if line.trim().is_empty() {
                continue;
            }
            records.push(serde_json::from_str::<OutboxRecord>(&line)?);
        }
        let as_of_seq = records.last().map(|record| record.seq).unwrap_or(0);
        Ok(OutboxSnapshot::At { as_of_seq, records })
    }

    /// The relay cursor, or `None` when no relay has acknowledged this file.
    pub fn last_replayed_seq(&self) -> SFResult<Option<u64>> {
        let path = self.cursor_path();
        match fs::read_to_string(&path) {
            Ok(text) => {
                let text = text.trim();
                if text.is_empty() {
                    return Ok(None);
                }
                text.parse::<u64>()
                    .map(Some)
                    .map_err(|e| SFError::IO(format!("{} is not a cursor: {e}", path.display())))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(SFError::IO(error.to_string())),
        }
    }

    /// Records the relay has not acknowledged yet. A missing file stays
    /// `Unread`; an empty but present file is an explicit snapshot at seq 0.
    pub fn unread(&self) -> SFResult<OutboxSnapshot> {
        let snapshot = self.read_snapshot()?;
        let OutboxSnapshot::At { as_of_seq, records } = snapshot else {
            return Ok(snapshot);
        };
        let after = self.last_replayed_seq()?.unwrap_or(0);
        Ok(OutboxSnapshot::At {
            as_of_seq,
            records: records
                .into_iter()
                .filter(|record| record.seq > after)
                .collect(),
        })
    }

    pub fn status(&self) -> SFResult<OutboxStatus> {
        let snapshot = self.read_snapshot()?;
        let last_replayed_seq = self.last_replayed_seq()?;
        match snapshot {
            OutboxSnapshot::Unread { .. } => Ok(OutboxStatus {
                state: OutboxState::Unread,
                depth: 0,
                as_of_seq: None,
                last_replayed_seq,
                lag: 0,
            }),
            OutboxSnapshot::At { as_of_seq, records } => {
                let depth = records.len() as u64;
                let lag = match last_replayed_seq {
                    Some(cursor) => {
                        records.iter().filter(|record| record.seq > cursor).count() as u64
                    }
                    None => depth,
                };
                Ok(OutboxStatus {
                    state: if last_replayed_seq.is_some() {
                        OutboxState::Ready
                    } else {
                        OutboxState::Unread
                    },
                    depth,
                    as_of_seq: Some(as_of_seq),
                    last_replayed_seq,
                    lag,
                })
            }
        }
    }

    /// Advance the relay cursor only after the canonical write committed.
    /// Replaying after a crash between those two steps is safe by identity.
    pub fn write_cursor(&self, seq: u64) -> SFResult<()> {
        self.ensure_dir()?;
        cog_core::atomic_write::write_bytes(
            &self.cursor_path(),
            format!("{seq}\n").as_bytes(),
            cog_core::atomic_write::Durability::SurvivesPowerLoss,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone as _, Utc};

    fn fields(id: &str) -> EnvelopeFields {
        EnvelopeFields {
            event_id: id.into(),
            at: Utc.with_ymd_and_hms(2026, 12, 12, 12, 0, 0).unwrap(),
            kind: "task_defined".into(),
            step: "defined".into(),
            payload_version: 1,
            agent_id: "agent-a".into(),
            task_id: Some("p2-test".into()),
            causation_id: None,
            idempotency_key: "p2-test:defined:1".into(),
            session: None,
            workspace: Some("default".into()),
            writer: "agent-a".into(),
            attributes: "{}".into(),
        }
    }

    #[test]
    fn an_absent_outbox_is_unread_not_an_empty_success() {
        let dir = tempfile::tempdir().unwrap();
        let outbox = LocalOutbox::new(dir.path());
        assert!(matches!(
            outbox.read_snapshot().unwrap(),
            OutboxSnapshot::Unread { .. }
        ));
        let status = outbox.status().unwrap();
        assert_eq!(status.state, OutboxState::Unread);
        assert_eq!(status.depth, 0);
    }

    #[test]
    fn an_offline_append_is_visible_and_has_no_canonical_success() {
        let dir = tempfile::tempdir().unwrap();
        let outbox = LocalOutbox::new(dir.path());
        outbox
            .append(&fields("E0000000000000000000000001"))
            .unwrap();
        outbox
            .append(&fields("E0000000000000000000000002"))
            .unwrap();

        let status = outbox.status().unwrap();
        assert_eq!(status.state, OutboxState::Unread);
        assert_eq!(status.depth, 2);
        assert_eq!(status.as_of_seq, Some(2));
        assert_eq!(status.last_replayed_seq, None);
        assert_eq!(status.lag, 2);

        let unread = outbox.unread().unwrap();
        match unread {
            OutboxSnapshot::At { as_of_seq, records } => {
                assert_eq!(as_of_seq, 2);
                assert_eq!(records.len(), 2);
                assert_eq!(records[0].envelope.event_id, "E0000000000000000000000001");
            }
            OutboxSnapshot::Unread { .. } => panic!("an existing file is a snapshot"),
        }
    }

    #[test]
    fn the_cursor_moves_only_after_the_relay_acknowledges() {
        let dir = tempfile::tempdir().unwrap();
        let outbox = LocalOutbox::new(dir.path());
        outbox
            .append(&fields("E0000000000000000000000001"))
            .unwrap();
        outbox
            .append(&fields("E0000000000000000000000002"))
            .unwrap();
        outbox.write_cursor(1).unwrap();

        let status = outbox.status().unwrap();
        assert_eq!(status.state, OutboxState::Ready);
        assert_eq!(status.last_replayed_seq, Some(1));
        assert_eq!(status.lag, 1);
        match outbox.unread().unwrap() {
            OutboxSnapshot::At { records, .. } => {
                assert_eq!(records.len(), 1);
                assert_eq!(records[0].seq, 2);
            }
            OutboxSnapshot::Unread { .. } => panic!("a cursor makes the file readable"),
        }
    }
}
