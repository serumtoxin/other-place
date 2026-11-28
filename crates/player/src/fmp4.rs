use std::sync::Arc;

use anyhow::{Result, bail};

#[derive(Clone, Debug, PartialEq)]
pub enum Codec {
    H264 { nal_len: usize, params: Vec<u8> },
    Hevc { nal_len: usize, params: Vec<u8> },
    Aac { asc: Arc<[u8]> },
    Other,
}

#[derive(Clone, Debug)]
pub struct Track {
    pub id: u32,
    pub timescale: u32,
    pub codec: Codec,
    default_duration: u32,
    default_size: u32,
    default_flags: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Init {
    pub tracks: Vec<Track>,
}

impl Init {
    pub fn track(&self, id: u32) -> Option<&Track> {
        self.tracks.iter().find(|t| t.id == id)
    }

    pub fn video(&self) -> Option<&Track> {
        self.tracks.iter().find(|t| matches!(t.codec, Codec::H264 { .. } | Codec::Hevc { .. }))
    }
}

#[derive(Debug)]
pub struct Sample {
    pub track: u32,
    pub dts: u64,
    pub pts: i64,
    pub key: bool,
    pub data: Vec<u8>,
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(i..i + 8)?.try_into().ok()?))
}

fn boxes(data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut i = 0;
    std::iter::from_fn(move || {
        let size = u32_at(data, i)? as usize;
        let kind = data.get(i + 4..i + 8)?;
        let (header, size) = match size {
            1 => (16, u64_at(data, i + 8)? as usize),
            0 => (8, data.len() - i),
            s => (8, s),
        };
        if size < header || i + size > data.len() {
            return None;
        }
        let payload = &data[i + header..i + size];
        i += size;
        Some((kind, payload))
    })
}

fn child<'a>(data: &'a [u8], kind: &[u8]) -> Option<&'a [u8]> {
    boxes(data).find(|(k, _)| *k == kind).map(|(_, p)| p)
}

fn annexb(out: &mut Vec<u8>, nal: &[u8]) {
    out.extend_from_slice(&[0, 0, 0, 1]);
    out.extend_from_slice(nal);
}

fn parse_avcc(b: &[u8]) -> Option<Codec> {
    let nal_len = (*b.get(4)? as usize & 3) + 1;
    let mut params = Vec::new();
    let mut i = 5;
    for pass in 0..2 {
        let count = *b.get(i)? as usize & if pass == 0 { 0x1f } else { 0xff };
        i += 1;
        for _ in 0..count {
            let len = u16_at(b, i)? as usize;
            annexb(&mut params, b.get(i + 2..i + 2 + len)?);
            i += 2 + len;
        }
    }
    Some(Codec::H264 { nal_len, params })
}

fn parse_hvcc(b: &[u8]) -> Option<Codec> {
    let nal_len = (*b.get(21)? as usize & 3) + 1;
    let arrays = *b.get(22)? as usize;
    let mut params = Vec::new();
    let mut i = 23;
    for _ in 0..arrays {
        let count = u16_at(b, i + 1)? as usize;
        i += 3;
        for _ in 0..count {
            let len = u16_at(b, i)? as usize;
            annexb(&mut params, b.get(i + 2..i + 2 + len)?);
            i += 2 + len;
        }
    }
    Some(Codec::Hevc { nal_len, params })
}

fn parse_esds(b: &[u8]) -> Option<Vec<u8>> {
    fn descriptor(b: &[u8], mut i: usize) -> Option<(u8, usize, usize)> {
        let tag = *b.get(i)?;
        i += 1;
        let mut len = 0usize;
        for _ in 0..4 {
            let c = *b.get(i)?;
            i += 1;
            len = (len << 7) | (c & 0x7f) as usize;
            if c & 0x80 == 0 {
                break;
            }
        }
        Some((tag, i, len))
    }
    let (tag, mut i, _) = descriptor(b, 4)?;
    if tag != 0x03 {
        return None;
    }
    let flags = *b.get(i + 2)?;
    i += 3;
    if flags & 0x80 != 0 {
        i += 2;
    }
    if flags & 0x40 != 0 {
        i += 1 + *b.get(i)? as usize;
    }
    if flags & 0x20 != 0 {
        i += 2;
    }
    let (tag, i, _) = descriptor(b, i)?;
    if tag != 0x04 {
        return None;
    }
    let (tag, i, len) = descriptor(b, i + 13)?;
    if tag != 0x05 {
        return None;
    }
    Some(b.get(i..i + len)?.to_vec())
}

fn parse_sample_entry(stsd: &[u8]) -> Codec {
    let Some((kind, entry)) = boxes(stsd.get(8..).unwrap_or_default()).next() else { return Codec::Other };
    match kind {
        b"avc1" | b"avc3" => entry.get(78..).and_then(|c| child(c, b"avcC")).and_then(parse_avcc),
        b"hvc1" | b"hev1" => entry.get(78..).and_then(|c| child(c, b"hvcC")).and_then(parse_hvcc),
        b"mp4a" => entry
            .get(28..)
            .and_then(|c| child(c, b"esds"))
            .and_then(parse_esds)
            .map(|asc| Codec::Aac { asc: asc.into() }),
        _ => None,
    }
    .unwrap_or(Codec::Other)
}

pub fn parse_init(data: &[u8]) -> Result<Init> {
    let Some(moov) = child(data, b"moov") else { bail!("fMP4 init has no moov") };
    let mut init = Init::default();
    for (kind, trak) in boxes(moov) {
        if kind != b"trak" {
            continue;
        }
        let Some(tkhd) = child(trak, b"tkhd") else { continue };
        let id = if tkhd[0] == 1 { u32_at(tkhd, 20) } else { u32_at(tkhd, 12) }.unwrap_or(0);
        let Some(mdia) = child(trak, b"mdia") else { continue };
        let timescale = child(mdia, b"mdhd")
            .and_then(|m| if m[0] == 1 { u32_at(m, 20) } else { u32_at(m, 12) })
            .unwrap_or(90_000);
        let codec = child(mdia, b"minf")
            .and_then(|m| child(m, b"stbl"))
            .and_then(|s| child(s, b"stsd"))
            .map(parse_sample_entry)
            .unwrap_or(Codec::Other);
        init.tracks.push(Track { id, timescale, codec, default_duration: 0, default_size: 0, default_flags: 0 });
    }
    if let Some(mvex) = child(moov, b"mvex") {
        for (kind, trex) in boxes(mvex) {
            if kind != b"trex" {
                continue;
            }
            let id = u32_at(trex, 4).unwrap_or(0);
            if let Some(t) = init.tracks.iter_mut().find(|t| t.id == id) {
                t.default_duration = u32_at(trex, 12).unwrap_or(0);
                t.default_size = u32_at(trex, 16).unwrap_or(0);
                t.default_flags = u32_at(trex, 20).unwrap_or(0);
            }
        }
    }
    if init.tracks.is_empty() {
        bail!("fMP4 init has no tracks");
    }
    Ok(init)
}

struct Run {
    track: u32,
    offset: usize,
    samples: Vec<(u64, i64, u32, bool)>,
}

fn parse_moof(init: &Init, moof: &[u8], moof_start: usize) -> Vec<Run> {
    let mut runs = Vec::new();
    for (kind, traf) in boxes(moof) {
        if kind != b"traf" {
            continue;
        }
        let Some(tfhd) = child(traf, b"tfhd") else { continue };
        let flags = u32_at(tfhd, 0).unwrap_or(0) & 0xffffff;
        let track_id = u32_at(tfhd, 4).unwrap_or(0);
        let Some(track) = init.track(track_id) else { continue };
        let mut i = 8;
        let mut base = moof_start;
        if flags & 0x1 != 0 {
            base = u64_at(tfhd, i).unwrap_or(0) as usize;
            i += 8;
        }
        if flags & 0x2 != 0 {
            i += 4;
        }
        let mut def_duration = track.default_duration;
        let mut def_size = track.default_size;
        let mut def_flags = track.default_flags;
        if flags & 0x8 != 0 {
            def_duration = u32_at(tfhd, i).unwrap_or(0);
            i += 4;
        }
        if flags & 0x10 != 0 {
            def_size = u32_at(tfhd, i).unwrap_or(0);
            i += 4;
        }
        if flags & 0x20 != 0 {
            def_flags = u32_at(tfhd, i).unwrap_or(0);
        }
        let mut dts = child(traf, b"tfdt")
            .and_then(|t| if t[0] == 1 { u64_at(t, 4) } else { u32_at(t, 4).map(u64::from) })
            .unwrap_or(0);
        for (kind, trun) in boxes(traf) {
            if kind != b"trun" {
                continue;
            }
            let version = trun[0];
            let tflags = u32_at(trun, 0).unwrap_or(0) & 0xffffff;
            let count = u32_at(trun, 4).unwrap_or(0) as usize;
            let mut j = 8;
            let mut offset = base;
            if tflags & 0x1 != 0 {
                offset = (base as i64 + u32_at(trun, j).unwrap_or(0) as i32 as i64) as usize;
                j += 4;
            }
            let mut first_flags = None;
            if tflags & 0x4 != 0 {
                first_flags = u32_at(trun, j);
                j += 4;
            }
            let mut samples = Vec::with_capacity(count);
            for n in 0..count {
                let mut take = |bit: u32| {
                    if tflags & bit != 0 {
                        let v = u32_at(trun, j);
                        j += 4;
                        v
                    } else {
                        None
                    }
                };
                let duration = take(0x100).unwrap_or(def_duration);
                let size = take(0x200).unwrap_or(def_size);
                let sflags = take(0x400).or(if n == 0 { first_flags } else { None }).unwrap_or(def_flags);
                let cto = take(0x800).map_or(0, |v| if version == 0 { v as i64 } else { v as i32 as i64 });
                let key = sflags & 0x0001_0000 == 0;
                samples.push((dts, dts as i64 + cto, size, key));
                dts += duration as u64;
            }
            runs.push(Run { track: track_id, offset, samples });
        }
    }
    runs
}

#[derive(Default)]
pub struct FragmentReader {
    buf: Vec<u8>,
    base: usize,
    pending: Vec<Run>,
}

impl FragmentReader {
    pub fn feed(&mut self, init: &Init, data: &[u8], out: &mut Vec<Sample>) {
        self.buf.extend_from_slice(data);
        loop {
            let Some(size) = u32_at(&self.buf, 0) else { break };
            let (header, size) = match size {
                1 => match u64_at(&self.buf, 8) {
                    Some(s) => (16, s as usize),
                    None => break,
                },
                s => (8, s as usize),
            };
            if size < header {
                self.buf.clear();
                break;
            }
            if self.buf.len() < size {
                break;
            }
            let kind: [u8; 4] = self.buf[4..8].try_into().unwrap();
            match &kind {
                b"moof" => self.pending = parse_moof(init, &self.buf[header..size], self.base),
                b"mdat" => {
                    for run in self.pending.drain(..) {
                        let mut pos = run.offset;
                        for (dts, pts, len, key) in run.samples {
                            let (start, end) = (pos.wrapping_sub(self.base), pos.wrapping_sub(self.base) + len as usize);
                            pos += len as usize;
                            let Some(bytes) = self.buf.get(start..end) else { continue };
                            out.push(Sample { track: run.track, dts, pts, key, data: bytes.to_vec() });
                        }
                    }
                }
                _ => {}
            }
            self.buf.drain(..size);
            self.base += size;
        }
    }
}

pub fn to_annexb(sample: &[u8], nal_len: usize, params: &[u8], key: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(sample.len() + params.len() + 16);
    if key {
        out.extend_from_slice(params);
    }
    let mut i = 0;
    while i + nal_len <= sample.len() {
        let len = sample[i..i + nal_len].iter().fold(0usize, |a, &b| (a << 8) | b as usize);
        i += nal_len;
        if i + len > sample.len() {
            break;
        }
        annexb(&mut out, &sample[i..i + len]);
        i += len;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn esds_asc() {
        let esds = [
            0, 0, 0, 0, 0x03, 0x19, 0, 1, 0, 0x04, 0x11, 0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x05, 0x02, 0x12,
            0x10, 0x06, 0x01, 0x02,
        ];
        assert_eq!(parse_esds(&esds), Some(vec![0x12, 0x10]));
    }
}
