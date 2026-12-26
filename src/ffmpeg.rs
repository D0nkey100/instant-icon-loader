//! Grabs a single frame by running ffmpeg.exe with no console window.

use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const TIMEOUT: Duration = Duration::from_secs(15);

pub enum Input<'a> {
    Path(&'a Path),
    Bytes(&'a [u8]),
}

/// Returns one encoded frame (PNG when `alpha`, else BMP), at most `cx` pixels on
/// its longest side. `seek` is seconds into the file.
pub fn grab_frame(input: Input, cx: u32, seek: Option<u32>, alpha: bool) -> Option<Vec<u8>> {
    let mut cmd = Command::new(crate::config::ffmpeg_path());
    cmd.args(["-hide_banner", "-loglevel", "error"]);
    if let Some(s) = seek {
        cmd.args(["-ss", &s.to_string()]);
    }
    match &input {
        Input::Path(p) => {
            cmd.arg("-nostdin").arg("-i").arg(p);
            cmd.stdin(Stdio::null());
        }
        Input::Bytes(_) => {
            cmd.args(["-i", "pipe:0"]);
            cmd.stdin(Stdio::piped());
        }
    }
    // Only ever shrink here; small sources are upscaled crisply by render::fit.
    let scale = format!(
        "scale=w='min({cx},iw)':h='min({cx},ih)':force_original_aspect_ratio=decrease"
    );
    cmd.args(["-an", "-sn", "-frames:v", "1", "-vf", &scale]);
    if alpha {
        cmd.args(["-c:v", "png", "-pix_fmt", "rgba"]);
    } else {
        cmd.args(["-c:v", "bmp", "-pix_fmt", "bgr24"]);
    }
    cmd.args(["-f", "image2pipe", "pipe:1"]);
    cmd.stdout(Stdio::piped()).stderr(Stdio::null());
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd.spawn().ok()?;
    if let Input::Bytes(bytes) = input {
        let mut stdin = child.stdin.take()?;
        let data = bytes.to_vec();
        thread::spawn(move || {
            let _ = stdin.write_all(&data);
        });
    }
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    let out = rx.recv_timeout(TIMEOUT);
    if out.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    out.ok().filter(|b| !b.is_empty())
}
