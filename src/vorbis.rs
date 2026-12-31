use lewton::inside_ogg::OggStreamReader;
use rodio::Source;
use std::{
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    ops::Range,
    path::Path,
    sync::mpsc::{sync_channel, Receiver, SyncSender},
    time::Duration,
};

type Reader = OggStreamReader<BufReader<File>>;

// Vorbis granules are PCM frames, independent of the channel count.
fn region(tags: &[(String, String)], total: u64) -> Option<Range<u64>> {
    let mut values = [None; 2];
    for (name, value) in tags {
        if let Some(i) = ["LOOPSTART", "LOOPLENGTH"]
            .iter()
            .position(|k| name.eq_ignore_ascii_case(k))
        {
            let n = value.trim().parse::<u64>().ok()?;
            if values[i].replace(n).is_some_and(|old| old != n) {
                return None;
            }
        }
    }
    let start = values[0].unwrap_or(0);
    let end = match values[1] {
        Some(n) => start.checked_add(n)?,
        None => total,
    };
    (start < end && end <= total).then_some(start..end)
}

// Read only the last possible Ogg page (27 + 255 + 255 * 255 bytes).
fn last_page(f: &mut File) -> Option<(u32, u64)> {
    let size = f.metadata().ok()?.len().min(65307) as usize;
    f.seek(SeekFrom::End(-(size as i64))).ok()?;
    let mut buf = vec![0; size];
    f.read_exact(&mut buf).ok()?;
    f.rewind().ok()?;
    for (i, h) in buf.windows(27).enumerate().rev() {
        if &h[..5] != b"OggS\0" || h[5] & 4 == 0 {
            continue;
        }
        let first = i + 27 + h[26] as usize;
        if first > size
            || first
                + buf[i + 27..first]
                    .iter()
                    .map(|&n| n as usize)
                    .sum::<usize>()
                != size
        {
            continue;
        }
        let end = u64::from_le_bytes(h[6..14].try_into().ok()?);
        if end != 0 && end != u64::MAX {
            return Some((u32::from_le_bytes(h[14..18].try_into().ok()?), end));
        }
    }
    None
}

pub struct Vorbis {
    rate: u32,
    channels: u16,
    rx: Receiver<Vec<i16>>,
    chunk: std::vec::IntoIter<i16>,
    pub range: Range<u64>,
    tail: u64,
}
pub fn comments(path: &Path) -> Option<Vec<(String, String)>> {
    let reader = Reader::new(BufReader::new(File::open(path).ok()?)).ok()?;
    Some(reader.comment_hdr.comment_list)
}
impl Vorbis {
    pub fn open(path: &Path) -> Option<Self> {
        Self::start(path, false)
    }
    /// For measuring: decodes at low priority.
    pub fn open_quietly(path: &Path) -> Option<Self> {
        Self::start(path, true)
    }
    /// The track as heard over ten minutes: successive stretches of this stream, in
    /// frames, and how often each is heard. Loop tails make later passes sound different.
    pub fn stretches(&self) -> Vec<(u64, u64)> {
        let Range { start, end } = self.range;
        let (lap, tail, rate) = (end - start, self.tail, self.rate as u64);
        if tail == 0 {
            return vec![(end, 1)];
        }
        let fill = |from: u64, lap| (600 * rate).saturating_sub(from).div_ceil(lap);
        if tail <= lap && lap >= 10 * rate {
            // Later laps differ only under the tail, so the rest is not decoded twice.
            // 0.4 s more, the measuring window, keeps the tail out of what follows.
            let head = (tail + rate * 2 / 5).min(lap);
            let laps = fill(end, lap);
            return vec![(start, 1), (head, 1), (lap - head, 1 + laps), (head, laps)];
        }
        // Tails pile up over the first laps. From then on all laps are the same, and a
        // few seconds of them include the seams.
        let first = end + (tail.div_ceil(lap).min(16) - 1) * lap;
        let steady = (5 * rate).div_ceil(lap) * lap;
        vec![(first, 1), (steady, fill(first, steady))]
    }
    fn start(path: &Path, quiet: bool) -> Option<Self> {
        let mut file = File::open(path).ok()?;
        let (serial, total) = last_page(&mut file)?;
        let reader = Reader::new(BufReader::new(file)).ok()?;
        if reader.stream_serial() != serial {
            return None;
        }
        let rate = reader.ident_hdr.audio_sample_rate;
        let channels = reader.ident_hdr.audio_channels as u16;
        if rate == 0 || channels == 0 {
            return None;
        }
        let range = region(&reader.comment_hdr.comment_list, total).unwrap_or(0..total);
        let (tx, rx) = sync_channel(8);
        let bounds = range.clone();
        let tail = if enabled(&reader.comment_hdr.comment_list) {
            total - range.end
        } else {
            0
        };
        let path = path.to_owned();
        std::thread::Builder::new()
            .name("vorbis".into())
            .spawn(move || {
                if quiet {
                    crate::loudness::lower_priority();
                }
                produce(reader, bounds, tx, &path, tail);
            })
            .ok()?;
        let chunk = rx.recv().ok()?.into_iter();
        Some(Self {
            rate,
            channels,
            rx,
            chunk,
            range,
            tail,
        })
    }
}

// Continue the original Vorbis decoder including its partial boundary packet.
// A tail is never a separate rodio Sink, so it shares transport and fade gain.
struct Tail {
    reader: Reader,
    packet: std::vec::IntoIter<i16>,
    left: u64,
}
impl Tail {
    fn sample(&mut self) -> Option<i16> {
        if self.left == 0 {
            return Some(0);
        }
        while self.packet.len() == 0 {
            self.packet = self.reader.read_dec_packet_itl().ok()??.into_iter();
        }
        self.left -= 1;
        self.packet.next()
    }
}
fn enabled(tags: &[(String, String)]) -> bool {
    let mut values = tags
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("LOOPTAIL"))
        .map(|(_, v)| v.trim());
    values.next() == Some("1") && values.all(|v| v == "1")
}
fn clip(sum: i32) -> i16 {
    sum.clamp(i16::MIN as i32, i16::MAX as i32) as i16
}

// Keep disk I/O, decoder reset and preroll off the audio callback.
// Eight 4096-sample buffers give about 370 ms of headroom at 44.1 kHz stereo.
fn produce(
    mut reader: Reader,
    r: Range<u64>,
    tx: SyncSender<Vec<i16>>,
    path: &Path,
    tail: u64,
) -> Option<()> {
    let ch = reader.ident_hdr.audio_channels as usize;
    let rate = reader.ident_hdr.audio_sample_rate as u64;
    let serial = reader.stream_serial();
    let mut buf = Vec::with_capacity(4096);
    let mut cached = Vec::new();
    let short = r.end - r.start <= 65536 / ch as u64;
    let mut tails: Vec<Tail> = Vec::new();
    let mut remainder = Vec::new();
    let tail_samples = tail.checked_mul(ch as u64)?;
    let mut from = 0;
    let mut pos = 0;
    loop {
        while pos < r.end {
            let mut packet = reader.read_dec_packet_itl().ok()??;
            if reader.stream_serial() != serial {
                return None;
            }
            let next = pos + (packet.len() / ch) as u64;
            if next > from {
                let a = (from.saturating_sub(pos) as usize) * ch;
                let b = ((next.min(r.end) - pos) as usize) * ch;
                if short && next > r.start {
                    cached
                        .extend_from_slice(&packet[(r.start.saturating_sub(pos) as usize) * ch..b]);
                }
                if tail > 0 && next >= r.end {
                    remainder = packet.split_off(b);
                }
                if !tails.is_empty() {
                    for x in &mut packet[a..b] {
                        let mut sum = *x as i32;
                        for voice in &mut tails {
                            sum += voice.sample()? as i32;
                        }
                        *x = clip(sum);
                    }
                    tails.retain(|v| v.left != 0);
                }
                push(&tx, &mut buf, &packet[a..b])?;
            }
            pos = next;
        }
        if short {
            if cached.is_empty() {
                return None;
            }
            // Fold successive sections of a long release into a tiny repeating body.
            if tail_samples > 0 {
                let mut voice = Tail {
                    reader,
                    packet: remainder.into_iter(),
                    left: tail_samples,
                };
                let mut sums: Vec<i64> = cached.iter().map(|&v| v as i64).collect();
                while voice.left > 0 {
                    for (x, sum) in cached.iter_mut().zip(&mut sums) {
                        *sum = sum.saturating_add(voice.sample()? as i64);
                        *x = (*sum).clamp(-32768, 32767) as i16;
                    }
                    push(&tx, &mut buf, &cached)?;
                }
            }
            loop {
                push(&tx, &mut buf, &cached)?;
            }
        }
        if tail_samples > 0 {
            // Bound simultaneous decoders for extreme tail-to-loop ratios.
            if tails.len() == 16 {
                tails.remove(0);
            }
            tails.push(Tail {
                reader,
                packet: std::mem::take(&mut remainder).into_iter(),
                left: tail_samples,
            });
            reader = Reader::new(BufReader::new(File::open(path).ok()?)).ok()?;
        }
        from = r.start;
        // For a long intro, seek early and use a completed page as an absolute anchor.
        if from > rate * 5 && reader.seek_absgp_pg(from - rate * 2).is_ok() {
            while reader.get_last_absgp().is_none() {
                if !matches!(reader.read_dec_packet_itl(), Ok(Some(_))) {
                    break;
                }
            }
            if let Some(anchor) = reader.get_last_absgp().filter(|&a| a > 0 && a < from) {
                pos = anchor;
                continue;
            }
        }
        if tail_samples > 0 && from <= rate * 5 {
            pos = 0;
            continue;
        }
        let mut file = reader.into_inner().into_inner();
        file.rewind().ok()?;
        reader = Reader::new(file).ok()?;
        pos = 0;
    }
}
fn push(tx: &SyncSender<Vec<i16>>, buf: &mut Vec<i16>, mut samples: &[i16]) -> Option<()> {
    while !samples.is_empty() {
        let n = (4096 - buf.len()).min(samples.len());
        buf.extend_from_slice(&samples[..n]);
        samples = &samples[n..];
        if buf.len() == 4096 {
            tx.send(std::mem::replace(buf, Vec::with_capacity(4096)))
                .ok()?;
        }
    }
    Some(())
}
impl Iterator for Vorbis {
    type Item = i16;
    fn next(&mut self) -> Option<i16> {
        if let Some(x) = self.chunk.next() {
            return Some(x);
        }
        self.chunk = self.rx.recv().ok()?.into_iter();
        self.chunk.next()
    }
}
impl Source for Vorbis {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> u16 {
        self.channels
    }
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tags() {
        assert!(!enabled(&[]));
        assert!(!enabled(&[("LOOPTAIL".into(), "0".into())]));
        assert!(enabled(&[("looptail".into(), "1".into())]));
        assert!(!enabled(&[("LOOPTAIL".into(), "2".into())]));
        let parse = |pairs: &[(&str, &str)]| {
            region(
                &pairs
                    .iter()
                    .map(|(a, b)| (a.to_string(), b.to_string()))
                    .collect::<Vec<_>>(),
                100,
            )
        };
        assert_eq!(parse(&[]), Some(0..100));
        assert_eq!(
            parse(&[("loopstart", "12"), ("LOOPEND", "24")]),
            Some(12..100)
        );
        assert_eq!(
            parse(&[("looplength", "4"), ("LOOPSTART", "10"), ("LOOPTAIL", "1")]),
            Some(10..14)
        );
        for bad in ["-1", "0", "101", "x", "18446744073709551615"] {
            assert_eq!(parse(&[("LOOPSTART", "1"), ("LOOPLENGTH", bad)]), None);
        }
        assert_eq!(parse(&[("LOOPSTART", "5"), ("LOOPEND", "3")]), Some(5..100));
        assert_eq!(parse(&[("LOOPLENGTH", "2"), ("LOOPEND", "3")]), Some(0..2));
        assert_eq!(parse(&[("LOOPSTART", "5"), ("loopstart", "7")]), None);
    }
    #[test]
    #[ignore = "LOOP_TEST_DIR points to local Vorbis files"]
    fn compare_loops() {
        let dir = std::env::var_os("LOOP_TEST_DIR").unwrap();
        let mut count = 0;
        for path in crate::scan(Path::new(&dir)) {
            if !path.extension().unwrap().eq_ignore_ascii_case("ogg") {
                continue;
            }
            count += 1;
            let mut output = Vorbis::open(&path).unwrap();
            let ch = output.channels as usize;
            let r = output.range.clone();
            let mut prev = vec![0i16; ch];
            let mut jump = 0;
            // Independent reference: decode linearly through EOF and sum every active release.
            let mut reference = Reader::new(BufReader::new(File::open(&path).unwrap())).unwrap();
            let mut tail = Vec::new();
            if reference
                .comment_hdr
                .comment_list
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("LOOPTAIL") && v.trim() == "1")
            {
                let mut skip = r.end as usize * ch;
                while let Some(block) = reference.read_dec_packet_itl().unwrap() {
                    let n = skip.min(block.len());
                    skip -= n;
                    tail.extend_from_slice(&block[n..]);
                }
            }
            let mut changed = 0;
            let mut clipped = 0;
            for pass in 0..3 {
                let mut reader = Reader::new(BufReader::new(File::open(&path).unwrap())).unwrap();
                let start = if pass == 0 { 0 } else { r.start };
                let mut pos = 0;
                let mut peak = 0;
                while pos < r.end {
                    let block = reader.read_dec_packet_itl().unwrap().unwrap();
                    for frame in block.chunks_exact(ch) {
                        if pos >= start {
                            for (c, &expected) in frame.iter().enumerate() {
                                let actual = output.next().unwrap();
                                let mut sum = expected as i64;
                                for lap in 0..pass {
                                    let idx =
                                        ((pos - start) + lap * (r.end - r.start)) as usize * ch + c;
                                    sum += tail.get(idx).copied().unwrap_or_default() as i64;
                                }
                                let mixed = sum.clamp(-32768, 32767) as i16;
                                if pass == 1 {
                                    changed += usize::from(mixed != expected);
                                    clipped += usize::from(mixed as i64 != sum);
                                }
                                let expected = mixed;
                                assert_eq!(
                                    actual, expected,
                                    "pass {pass}, frame {pos}, channel {c}"
                                );
                                if pass == 1 && pos == start {
                                    jump = jump.max(actual.abs_diff(prev[c]));
                                }
                                if pos < start + 441 || pos + 441 >= r.end {
                                    peak = peak.max(actual.unsigned_abs());
                                }
                                prev[c] = actual;
                            }
                        }
                        pos += 1;
                        if pos == r.end {
                            break;
                        }
                    }
                }
                if pass == 1 {
                    println!(
                        "tail_frames={} changed={changed} clipped={clipped}",
                        tail.len() / ch
                    );
                    println!(
                        "{:?} range={:?} rate={} seam_jump={} edge_peak={}",
                        path.file_name().unwrap(),
                        r,
                        output.rate,
                        jump,
                        peak
                    );
                }
            }
        }
        assert!(count > 0);
    }
}
