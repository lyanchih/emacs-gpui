use super::{Options, Update};
use anyhow::{Result, ensure};
use async_channel::Sender;
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
};

pub struct Stream(pub(crate) Child);
impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(crate) fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

pub(crate) fn ssh_command(host: &str, script: &str) -> Result<Command> {
    ensure!(
        !host.starts_with('-') && !host.chars().any(char::is_whitespace) && !host.is_empty(),
        "Invalid SSH destination"
    );
    let mut ssh = Command::new("ssh");
    ssh.args([
        "-T",
        "-oBatchMode=yes",
        "-oConnectTimeout=10",
        "-oServerAliveInterval=15",
        "--",
        host,
        "sh",
        "-c",
        &quoted(script),
    ]);
    Ok(ssh)
}

pub(super) fn open(options: &Options, tx: Sender<Update>) -> Result<Stream> {
    let host = options.host.as_deref();
    let script = include_str!("metrics.sh");
    let mut cmd = if let Some(host) = host {
        ssh_command(host, script)?
    } else {
        let mut shell = Command::new("sh");
        shell.args(["-c", script]);
        shell
    };
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let errors = tx.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            eprintln!("{line}");
            if errors.send_blocking(Update::Status(line)).is_err() {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        let mut sample = Vec::new();
        for bytes in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
            let line = String::from_utf8_lossy(&bytes).into_owned();
            if line != "__sample__" {
                sample.push(line);
                continue;
            }
            let update = Update::Sample(std::mem::take(&mut sample));
            if tx.send_blocking(update).is_err() {
                return;
            }
        }
        let _ = tx.send_blocking(Update::Status(
            "Stream closed · see *GPUI log* · g to restart".into(),
        ));
    });
    Ok(Stream(child))
}

pub fn metric(line: &str) -> Option<(&str, u32, &str)> {
    if let Some((_, tail)) = line.split_once("GR3D_FREQ ") {
        return Some(("GPU", tail.split_once('%')?.0.parse().ok()?, line));
    }
    let (name, rest) = line.split_once(' ')?;
    if name != "CPU" && name != "RAM" && !name.starts_with("GPU") {
        return None;
    }
    let mut fields = rest.splitn(2, ' ');
    Some((
        name,
        fields.next()?.parse().ok()?,
        fields.next().unwrap_or_default().trim(),
    ))
}

pub(super) fn remote(kind: &str, tx: Sender<Update>) -> Result<Stream> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Response {
        Table(super::Table),
        Catalog {
            catalog: Vec<[String; 2]>,
        },
        Message {
            stamp: String,
            topic: String,
            payload: String,
        },
        Status {
            status: String,
        },
    }
    let mut child = Command::new("python3")
        .args(["-P", "-u", "-c", include_str!("remote.py"), kind])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        let mut received = false;
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            received = true;
            let update = match serde_json::from_str(&line) {
                Ok(Response::Catalog { catalog }) => {
                    super::send_catalog(&catalog);
                    continue;
                }
                Ok(Response::Table(table)) => Update::Data(table),
                Ok(Response::Message {
                    stamp,
                    topic,
                    payload,
                }) => {
                    use base64::Engine;
                    base64::engine::general_purpose::STANDARD
                        .decode(payload)
                        .map_err(anyhow::Error::from)
                        .and_then(|data| super::tree::message(stamp, topic, &data))
                        .map(Update::Nodes)
                        .unwrap_or_else(|e| Update::Status(e.to_string()))
                }
                Ok(Response::Status { status }) => Update::Status(status),
                Err(e) => Update::Status(e.to_string()),
            };
            if tx.send_blocking(update).is_err() {
                return;
            }
        }
        if !received {
            let _ = tx.send_blocking(Update::Status("No response · check *GPUI log*".into()));
        }
        let _ = tx.send_blocking(Update::End);
    });
    Ok(Stream(child))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn jetson_and_desktop_metrics() {
        let sample = "RAM 1800/7777MB CPU [10%@1020] GR3D_FREQ 83%@[918] GPU@47C";
        assert_eq!(metric(sample).unwrap().1, 83);
        assert_eq!(metric("GPU0 55  20/100 MiB").unwrap().1, 55);
        assert!(metric("GPU unavailable").is_none());
    }
    #[test]
    fn ssh_shell_roundtrip() {
        let name = "/tmp/spaces ' and $dollar.log";
        let script = format!("printf %s {}", quoted(name));
        let output = Command::new("sh")
            .args(["-c", &format!("sh -c {}", quoted(&script))])
            .output()
            .unwrap();
        assert_eq!(output.stdout, name.as_bytes());
    }
}
