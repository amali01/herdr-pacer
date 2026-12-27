//! What the tests of the real binary share: a sandbox with a home, config and
//! state of its own, and a fake Herdr on its socket.

use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

pub struct Sandbox(PathBuf);

impl Sandbox {
    pub fn new(name: &str) -> Sandbox {
        let dir = std::env::temp_dir().join(format!("herdr-pacer-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["cfg", "state"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        Sandbox(dir)
    }

    pub fn path(&self, file: &str) -> PathBuf {
        self.0.join(file)
    }

    /// A Herdr that gives each request the answer of `answer`; what it was asked.
    pub fn herdr(&self, answer: impl Fn(&Value) -> Value + Send + 'static) -> Arc<Mutex<Vec<Value>>> {
        let listener = std::os::unix::net::UnixListener::bind(self.path("sock")).unwrap();
        let asked = Arc::new(Mutex::new(vec![]));
        let log = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut line = String::new();
                let _ = BufReader::new(&stream).read_line(&mut line);
                let request: Value = serde_json::from_str(&line).unwrap_or_default();
                let reply = answer(&request);
                log.lock().unwrap().push(request);
                let _ = writeln!(&stream, "{reply}");
            }
        });
        asked
    }

    /// Whether the command succeeded, and what it said.
    pub fn run(&self, args: &[&str]) -> (bool, String) {
        self.run_with(args, &[])
    }

    pub fn run_with(&self, args: &[&str], env: &[(&str, &str)]) -> (bool, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_herdr-pacer"))
            .args(args)
            .env_clear()
            .env("HOME", &self.0)
            .env("HERDR_CONFIG_PATH", self.path("config.toml"))
            .env("HERDR_PLUGIN_CONFIG_DIR", self.path("cfg"))
            .env("HERDR_PACER_STATE_DIR", self.path("state"))
            .env("HERDR_SOCKET_PATH", self.path("sock"))
            .envs(env.iter().copied())
            .output()
            .unwrap();
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
