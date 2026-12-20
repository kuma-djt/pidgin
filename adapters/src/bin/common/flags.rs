//! Flags for the CLIs that run a feed. Each flag takes one value; `--config <file>` reads more
//! from a JSON object whose keys are the flags without their dashes
//! (`{"adapter": "mavlink", "listen": "udp:0.0.0.0:14550", ...}`). File paths in a config are
//! relative to the config file. A flag may not be given twice.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde_json::Value;

/// One CLI's flags.
pub struct Flags {
    pub usage: &'static str,
    /// Every flag the CLI takes, `--config` included.
    pub names: &'static [&'static str],
    /// Flags that name a file, read relative to the config file that gives them.
    pub files: &'static [&'static str],
}

impl Flags {
    /// Flags (`--config` adding those of its file) and the remaining paths.
    pub fn parse(&self, args: impl Iterator<Item = String>) -> Result<(BTreeMap<String, String>, Vec<String>), String> {
        let (mut flags, mut paths) = (BTreeMap::new(), Vec::new());
        let mut set = |name: String, v: String| match flags.insert(name, v) {
            Some(_) => Err(self.usage.to_owned()),
            None => Ok(()),
        };
        let mut args = args.into_iter();
        while let Some(a) = args.next() {
            if a == "--config" {
                let path = args.next().ok_or(self.usage)?;
                for (name, v) in self.config(Path::new(&path)).map_err(|e| format!("config {path}: {e}"))? {
                    set(name, v)?;
                }
            } else if self.names.contains(&a.as_str()) {
                let v = args.next().ok_or(self.usage)?;
                set(a, v)?;
            } else if a.starts_with("--") {
                return Err(self.usage.into());
            } else {
                paths.push(a);
            }
        }
        Ok((flags, paths))
    }

    /// The flags a config file gives, file paths made relative to the file's folder.
    pub fn config(&self, path: &Path) -> Result<Vec<(String, String)>, String> {
        let bytes = fs::read(path).map_err(|e| e.to_string())?;
        let Value::Object(obj) = serde_json::from_slice(&bytes).map_err(|e| e.to_string())? else {
            return Err("must be a JSON object".into());
        };
        let dir = path.parent().unwrap_or(Path::new(""));
        obj.into_iter()
            .map(|(k, v)| {
                let name = format!("--{k}");
                let v = match v {
                    Value::String(s) => s,
                    Value::Number(n) => n.to_string(),
                    _ => return Err(format!("{k:?} must be a string or a number")),
                };
                match name.as_str() {
                    "--config" => Err("a config cannot name another config".into()),
                    f if self.files.contains(&f) => Ok((name, dir.join(v).to_string_lossy().into_owned())),
                    f if self.names.contains(&f) => Ok((name, v)),
                    _ => Err(format!("{k:?} is not a flag")),
                }
            })
            .collect()
    }
}
