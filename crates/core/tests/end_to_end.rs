//! The real thing: a video with Japanese speech, a real Whisper model, and
//! subtitles at the end. Needs files that aren't in the repository, so it only
//! runs when asked to:
//!
//! ```bash
//! SUBLY_TEST_VIDEO=talk.mp4 cargo test -p subly-core --release --test end_to_end -- --nocapture
//! ```
//!
//! * `SUBLY_TEST_MODEL`: `large-v3`, `turbo`, `medium` or `small` (default)
//! * `SUBLY_TEST_EXPECT`: words, separated by commas, that must be heard
//! * `SUBLY_TEST_REAL_OPENAI`: translate for real, using your key. Otherwise a
//!   stand-in returns the Japanese, so nothing is sent anywhere.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::time::Instant;

use serde_json::{json, Value};
use subly_core::event::Event;
use subly_core::job::{ChunkStage, JobState, Phase};
use subly_core::models::ModelId;
use subly_core::pipeline::{start, JobRequest};
use subly_core::settings::Settings;

fn stand_in_openai() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut line, mut length) = (String::new(), 0);
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if let Some(l) = line.to_lowercase().strip_prefix("content-length:") {
                    length = l.trim().parse().unwrap();
                }
                if line.trim().is_empty() {
                    break;
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            let prompt: Value =
                serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
            let lines: Vec<Value> = prompt["translate"]
                .as_array()
                .unwrap()
                .iter()
                .map(|l| json!({ "id": l["id"], "en": format!("[{}]", l["ja"].as_str().unwrap()) }))
                .collect();
            let content = json!({ "lines": lines }).to_string();
            let reply = json!({ "choices": [{ "message": { "content": content } }] }).to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            )
            .unwrap();
        }
    });
    url
}

#[test]
fn a_real_video_becomes_subtitles() {
    let Some(video) = std::env::var_os("SUBLY_TEST_VIDEO").map(PathBuf::from) else {
        eprintln!("skipped: set SUBLY_TEST_VIDEO to run this");
        return;
    };
    if std::env::var_os("SUBLY_TEST_REAL_OPENAI").is_none() {
        std::env::set_var("SUBLY_OPENAI_BASE_URL", stand_in_openai());
        std::env::set_var("OPENAI_API_KEY", "sk-stand-in");
    }
    let model = std::env::var("SUBLY_TEST_MODEL").unwrap_or_else(|_| "small".into());
    let model: ModelId = serde_json::from_value(Value::String(model)).expect("a model name");

    let request = JobRequest {
        input: video.clone(),
        model,
        notes: std::env::var("SUBLY_TEST_NOTES").unwrap_or_default(),
        settings: Settings { save_japanese: true, ..Settings::default() },
    };
    let (tx, rx) = channel();
    let _job = start(request, move |e| tx.send((Instant::now(), e)).unwrap());

    let mut job = JobState::new(video);
    job.begin(Instant::now());
    let (mut printed, mut peak_memory) = (0, 0);
    for (at, event) in rx {
        if let Event::Failed(e) = &event {
            panic!("{e}");
        }
        job.apply(event, at);
        peak_memory = peak_memory.max(job.memory_mb);
        for line in &job.log[printed..] {
            println!("{:7.1} s  {}", line.at, line.text);
        }
        printed = job.log.len();
    }

    assert_eq!(job.phase, Phase::Finished);
    assert!(job.chunks.iter().all(|c| c.stage == ChunkStage::Done));
    let mut heard = String::new();
    for cue in job.chunks.iter().flat_map(|c| &c.cues) {
        println!(
            "{:8.2} → {:8.2}  {}  |  {}",
            cue.start,
            cue.end,
            cue.ja,
            cue.en.as_deref().unwrap()
        );
        heard.push_str(&cue.ja);
        assert!(cue.end > cue.start && cue.end <= job.duration + 0.5);
    }
    let seconds = job.seconds.unwrap();
    println!(
        "\n{:.0} s of video in {seconds:.1} s = {:.1}× real time · peak memory {peak_memory} MB · ${:.4}",
        job.duration, job.duration / seconds, job.cost_usd,
    );
    assert!(job.files.iter().all(|f| f.exists()));
    for word in std::env::var("SUBLY_TEST_EXPECT").unwrap_or_default().split(',') {
        assert!(heard.contains(word), "didn't hear “{word}” in: {heard}");
    }
}
