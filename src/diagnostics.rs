//! Optional metadata-only trace. No file names, paths or audio are logged.
use rodio::{Sink, Source};
use std::{
    fs::File,
    io::Write,
    sync::{
        atomic::{AtomicU16, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

struct Meter<S> {
    source: S,
    peak: Arc<AtomicU16>,
}
impl<S: Source<Item = i16>> Iterator for Meter<S> {
    type Item = i16;
    fn next(&mut self) -> Option<i16> {
        let sample = self.source.next()?;
        let mag = sample.unsigned_abs();
        if mag > self.peak.load(Ordering::Relaxed) {
            self.peak.store(mag, Ordering::Relaxed);
        }
        Some(sample)
    }
}
impl<S: Source<Item = i16>> Source for Meter<S> {
    fn current_frame_len(&self) -> Option<usize> {
        self.source.current_frame_len()
    }
    fn channels(&self) -> u16 {
        self.source.channels()
    }
    fn sample_rate(&self) -> u32 {
        self.source.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.source.total_duration()
    }
}

pub struct Trace {
    file: File,
    peak: Arc<AtomicU16>,
    last: Instant,
    position: Duration,
}
impl Trace {
    pub fn attach<S: Source<Item = i16> + Send + 'static>(sink: &Sink, source: S) -> Option<Self> {
        if std::env::args_os().any(|s| s == "--diagnose") {
            if let Ok(exe) = std::env::current_exe() {
                let path = exe.with_file_name("playback.log");
                let rotate = path.metadata().is_ok_and(|m| m.len() > 512 * 1024);
                if let Ok(mut file) = File::options()
                    .create(true)
                    .write(true)
                    .truncate(rotate)
                    .append(!rotate)
                    .open(path)
                {
                    let peak = Arc::new(AtomicU16::new(0));
                    let _ = writeln!(
                        file,
                        "start pid={} rate={} channels={}",
                        std::process::id(),
                        source.sample_rate(),
                        source.channels()
                    );
                    sink.append(Meter {
                        source,
                        peak: peak.clone(),
                    });
                    return Some(Self {
                        file,
                        peak,
                        last: Instant::now(),
                        position: Duration::ZERO,
                    });
                }
            }
        }
        sink.append(source);
        None
    }
    pub fn report(&mut self, sink: &Sink, old: Option<&Sink>, elapsed: f32) {
        if self.last.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last = Instant::now();
        let pos = sink.get_pos();
        let peak = self.peak.swap(0, Ordering::Relaxed);
        let _ = writeln!(
            self.file,
            "t={elapsed:.1} pos_ms={} advanced={} peak={} gain={:.3} old_gain={:.3} empty={}",
            pos.as_millis(),
            pos > self.position,
            peak,
            sink.volume(),
            old.map_or(0., Sink::volume),
            sink.empty()
        );
        self.position = pos;
        if self.file.metadata().is_ok_and(|m| m.len() > 512 * 1024) {
            let _ = self.file.set_len(0);
        }
    }
}
impl Drop for Trace {
    fn drop(&mut self) {
        let _ = writeln!(self.file, "stop or transition");
    }
}
