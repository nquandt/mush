use mush_platform::{Run, start};
use std::io::{Read, Write};

fn shell(script: &str) -> Vec<String> {
    let start: &[&str] = if cfg!(windows) {
        &["cmd.exe", "/d", "/c"]
    } else {
        &["sh", "-c"]
    };
    start
        .iter()
        .copied()
        .chain([script])
        .map(String::from)
        .collect()
}

fn run(r: &Run, input: &[u8]) -> (i32, String, String) {
    let mut p = start(r).unwrap();
    let reader = |f: Option<std::fs::File>| {
        std::thread::spawn(move || {
            let mut all = vec![];
            // A terminal ends with an error on Linux.
            let _ = f.map(|mut f| f.read_to_end(&mut all));
            String::from_utf8_lossy(&all).into_owned()
        })
    };
    let (out, err) = (reader(Some(p.output)), reader(p.errors));
    p.input.write_all(input).unwrap();
    if r.window.is_none() {
        drop(p.input);
        let code = p.exit.wait();
        return (code, out.join().unwrap(), err.join().unwrap());
    }
    let code = p.exit.wait();
    drop(p.input);
    drop(p.control);
    (code, out.join().unwrap(), err.join().unwrap())
}

#[test]
fn pipes_keep_the_output_and_the_errors_separate() {
    let script = if cfg!(windows) {
        "echo one& echo two 1>&2& exit 7"
    } else {
        "echo one; echo two >&2; exit 7"
    };
    let r = Run {
        command: shell(script),
        ..Run::default()
    };
    let (code, out, err) = run(&r, b"");
    assert_eq!((code, out.trim(), err.trim()), (7, "one", "two"));
}

#[test]
fn the_input_arrives() {
    let script = if cfg!(windows) { "findstr x" } else { "cat" };
    let r = Run {
        command: shell(script),
        ..Run::default()
    };
    assert_eq!(run(&r, b"xyz\n").1.trim(), "xyz");
}

#[test]
fn a_terminal_has_the_correct_size() {
    let script = if cfg!(windows) {
        "mode con & exit 3"
    } else {
        "stty size; test -t 0 && exit 3"
    };
    let r = Run {
        command: shell(script),
        window: Some((91, 33)),
        ..Run::default()
    };
    let (code, out, _) = run(&r, b"");
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("91") && out.contains("33"), "{out}");
}

#[test]
fn kill_stops_the_process() {
    for window in [None, Some((80, 24))] {
        let script = if cfg!(windows) {
            "ping -n 60 127.0.0.1"
        } else {
            "sleep 60 & sleep 60"
        };
        let p = start(&Run {
            command: shell(script),
            window,
            ..Run::default()
        })
        .unwrap();
        let mut out = p.output;
        let reader = std::thread::spawn(move || std::io::copy(&mut out, &mut std::io::sink()));
        let start = std::time::Instant::now();
        p.control.kill();
        p.exit.wait();
        drop((p.input, p.control));
        let _ = reader.join().unwrap();
        assert!(start.elapsed().as_secs() < 20);
    }
}

#[test]
fn an_unknown_program_or_account_is_an_error() {
    let no = Run {
        command: vec!["mush-no-such-program".into()],
        ..Run::default()
    };
    assert!(start(&no).is_err());
    let no = Run {
        user: Some("mush-no-such-user".into()),
        ..Run::default()
    };
    assert!(start(&no).is_err());
}
