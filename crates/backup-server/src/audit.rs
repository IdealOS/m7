//! `audit.log`: one JSON line for every write, delete and enrolment, and every one
//! refused, with the credential that asked. Appended and never rewritten by the server.

use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::Mutex;

pub struct Audit {
    file: Mutex<File>,
}

impl Audit {
    pub fn open(data: &Path) -> io::Result<Audit> {
        let file = OpenOptions::new().create(true).append(true).open(data.join("audit.log"))?;
        Ok(Audit { file: Mutex::new(file) })
    }

    /// Record `event` (an object of fields) with the time. A failure to write is logged,
    /// not returned: the request it records has already happened.
    pub fn record(&self, mut event: Value) {
        if let Value::Object(fields) = &mut event {
            fields.insert("time".into(), json!(crate::now()));
        }
        let mut line = event.to_string();
        line.push('\n');
        let mut file = self.file.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = file.write_all(line.as_bytes()) {
            log::error!("audit log: {e}; lost: {line}");
        }
    }
}
