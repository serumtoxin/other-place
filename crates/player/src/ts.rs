use std::collections::HashMap;

const TS_PACKET: usize = 188;
const STREAM_TYPE_H264: u8 = 0x1B;
const STREAM_TYPE_AAC_ADTS: u8 = 0x0F;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EsKind {
    Video,
    Audio,
}

#[derive(Debug)]
pub struct Pes {
    pub kind: EsKind,
    pub pts: Option<u64>,
    pub dts: Option<u64>,
    pub data: Vec<u8>,
}

#[derive(Default)]
struct PesAssembler {
    pts: Option<u64>,
    dts: Option<u64>,
    data: Vec<u8>,
    started: bool,
}

#[derive(Default)]
pub struct TsDemuxer {
    pmt_pid: Option<u16>,
    streams: HashMap<u16, EsKind>,
    assemblers: HashMap<u16, PesAssembler>,
}

impl TsDemuxer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn demux(&mut self, data: &[u8]) -> Vec<Pes> {
        let mut out = Vec::new();
        let mut offset = 0;
        while offset < data.len() && data[offset] != 0x47 {
            offset += 1;
        }
        while offset + TS_PACKET <= data.len() {
            let pkt = &data[offset..offset + TS_PACKET];
            offset += TS_PACKET;
            if pkt[0] != 0x47 {
                while offset < data.len() && data[offset] != 0x47 {
                    offset += 1;
                }
                continue;
            }
            self.packet(pkt, &mut out);
        }
        self.flush(&mut out);
        out
    }

    pub fn flush(&mut self, out: &mut Vec<Pes>) {
        let pids: Vec<u16> = self.assemblers.keys().copied().collect();
        for pid in pids {
            self.finish_pes(pid, out);
        }
    }

    fn packet(&mut self, pkt: &[u8], out: &mut Vec<Pes>) {
        let pusi = pkt[1] & 0x40 != 0;
        let pid = (((pkt[1] & 0x1F) as u16) << 8) | pkt[2] as u16;
        let afc = (pkt[3] >> 4) & 0x3;
        let mut payload_start = 4;
        if afc & 0x2 != 0 {
            payload_start += 1 + pkt[4] as usize;
        }
        if afc & 0x1 == 0 || payload_start >= TS_PACKET {
            return;
        }
        let payload = &pkt[payload_start..];

        if pid == 0 {
            self.parse_pat(payload, pusi);
        } else if Some(pid) == self.pmt_pid {
            self.parse_pmt(payload, pusi);
        } else if self.streams.contains_key(&pid) {
            if pusi {
                self.finish_pes(pid, out);
                self.start_pes(pid, payload);
            } else if let Some(asm) = self.assemblers.get_mut(&pid) {
                if asm.started {
                    asm.data.extend_from_slice(payload);
                }
            }
        }
    }

    fn section<'a>(payload: &'a [u8], pusi: bool) -> Option<&'a [u8]> {
        if !pusi {
            return None;
        }
        let pointer = *payload.first()? as usize;
        payload.get(1 + pointer..)
    }

    fn parse_pat(&mut self, payload: &[u8], pusi: bool) {
        let Some(sec) = Self::section(payload, pusi) else { return };
        if sec.len() < 8 || sec[0] != 0x00 {
            return;
        }
        let section_len = (((sec[1] & 0x0F) as usize) << 8) | sec[2] as usize;
        let end = (3 + section_len).saturating_sub(4).min(sec.len());
        let mut i = 8;
        while i + 4 <= end {
            let program = ((sec[i] as u16) << 8) | sec[i + 1] as u16;
            let pid = (((sec[i + 2] & 0x1F) as u16) << 8) | sec[i + 3] as u16;
            if program != 0 {
                self.pmt_pid = Some(pid);
                return;
            }
            i += 4;
        }
    }

    fn parse_pmt(&mut self, payload: &[u8], pusi: bool) {
        let Some(sec) = Self::section(payload, pusi) else { return };
        if sec.len() < 12 || sec[0] != 0x02 {
            return;
        }
        let section_len = (((sec[1] & 0x0F) as usize) << 8) | sec[2] as usize;
        let end = (3 + section_len).saturating_sub(4).min(sec.len());
        let program_info_len = (((sec[10] & 0x0F) as usize) << 8) | sec[11] as usize;
        let mut i = 12 + program_info_len;
        while i + 5 <= end {
            let stream_type = sec[i];
            let pid = (((sec[i + 1] & 0x1F) as u16) << 8) | sec[i + 2] as u16;
            let es_info_len = (((sec[i + 3] & 0x0F) as usize) << 8) | sec[i + 4] as usize;
            let kind = match stream_type {
                STREAM_TYPE_H264 => Some(EsKind::Video),
                STREAM_TYPE_AAC_ADTS => Some(EsKind::Audio),
                _ => None,
            };
            if let Some(kind) = kind {
                self.streams.insert(pid, kind);
            }
            i += 5 + es_info_len;
        }
    }

    fn start_pes(&mut self, pid: u16, payload: &[u8]) {
        let asm = self.assemblers.entry(pid).or_default();
        asm.data.clear();
        asm.pts = None;
        asm.dts = None;
        asm.started = false;
        if payload.len() < 9 || payload[0] != 0 || payload[1] != 0 || payload[2] != 1 {
            return;
        }
        let flags = payload[7];
        let header_len = payload[8] as usize;
        if flags & 0x80 != 0 && payload.len() >= 14 {
            asm.pts = Some(parse_timestamp(&payload[9..14]));
        }
        if flags & 0x40 != 0 && payload.len() >= 19 {
            asm.dts = Some(parse_timestamp(&payload[14..19]));
        }
        let start = 9 + header_len;
        if start <= payload.len() {
            asm.data.extend_from_slice(&payload[start..]);
            asm.started = true;
        }
    }

    fn finish_pes(&mut self, pid: u16, out: &mut Vec<Pes>) {
        let Some(kind) = self.streams.get(&pid).copied() else { return };
        let Some(asm) = self.assemblers.get_mut(&pid) else { return };
        if asm.started && !asm.data.is_empty() {
            out.push(Pes {
                kind,
                pts: asm.pts,
                dts: asm.dts,
                data: std::mem::take(&mut asm.data),
            });
        }
        asm.started = false;
    }
}

fn parse_timestamp(b: &[u8]) -> u64 {
    (((b[0] as u64 >> 1) & 0x07) << 30)
        | ((b[1] as u64) << 22)
        | (((b[2] as u64) >> 1) << 15)
        | ((b[3] as u64) << 7)
        | ((b[4] as u64) >> 1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdtsConfig {
    pub object_type: u8,
    pub freq_index: u8,
    pub channel_config: u8,
}

pub const AAC_SAMPLE_RATES: [u32; 13] = [
    96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
];

impl AdtsConfig {
    pub fn sample_rate(&self) -> u32 {
        AAC_SAMPLE_RATES
            .get(self.freq_index as usize)
            .copied()
            .unwrap_or(48000)
    }

    pub fn from_asc(asc: &[u8]) -> Option<Self> {
        let v = u16::from_be_bytes([*asc.first()?, *asc.get(1)?]);
        Some(Self { object_type: (v >> 11) as u8, freq_index: ((v >> 7) & 0xf) as u8, channel_config: ((v >> 3) & 0xf) as u8 })
    }

    pub fn audio_specific_config(&self) -> Vec<u8> {
        let v: u16 = ((self.object_type as u16) << 11)
            | ((self.freq_index as u16) << 7)
            | ((self.channel_config as u16) << 3);
        v.to_be_bytes().to_vec()
    }
}

pub fn split_adts(data: &[u8]) -> Vec<(AdtsConfig, &[u8])> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 7 <= data.len() {
        if data[i] != 0xFF || data[i + 1] & 0xF0 != 0xF0 {
            i += 1;
            continue;
        }
        let protection_absent = data[i + 1] & 0x01 != 0;
        let profile = (data[i + 2] >> 6) & 0x3;
        let freq_index = (data[i + 2] >> 2) & 0xF;
        let channel_config = ((data[i + 2] & 0x1) << 2) | (data[i + 3] >> 6);
        let frame_len = (((data[i + 3] & 0x3) as usize) << 11)
            | ((data[i + 4] as usize) << 3)
            | ((data[i + 5] as usize) >> 5);
        let header_len = if protection_absent { 7 } else { 9 };
        if frame_len < header_len || i + frame_len > data.len() {
            break;
        }
        out.push((
            AdtsConfig {
                object_type: profile + 1,
                freq_index,
                channel_config,
            },
            &data[i + header_len..i + frame_len],
        ));
        i += frame_len;
    }
    out
}

pub fn h264_is_keyframe(data: &[u8]) -> bool {
    let mut i = 0;
    while i + 3 < data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            let nal_type = data[i + 3] & 0x1F;
            if nal_type == 5 {
                return true;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    false
}

pub fn h264_is_disposable(data: &[u8]) -> bool {
    let mut slices = 0;
    let mut i = 0;
    while i + 3 < data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            let header = data[i + 3];
            match header & 0x1F {
                1..=5 => {
                    if header & 0x60 != 0 {
                        return false;
                    }
                    slices += 1;
                }
                7 | 8 => return false,
                _ => {}
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    slices > 0
}

pub fn video_access_units(pes: &[Pes]) -> Vec<(Option<u64>, Vec<u8>)> {
    let video: Vec<&Pes> = pes.iter().filter(|p| p.kind == EsKind::Video).collect();
    let mut buf = Vec::with_capacity(video.iter().map(|p| p.data.len()).sum());
    let mut starts = Vec::with_capacity(video.len());
    for p in &video {
        starts.push((buf.len(), p.pts));
        buf.extend_from_slice(&p.data);
    }
    let mut auds = Vec::new();
    let mut i = 0;
    while i + 3 < buf.len() {
        if buf[i] == 0 && buf[i + 1] == 0 && buf[i + 2] == 1 {
            if buf[i + 3] & 0x1F == 9 {
                auds.push(if i > 0 && buf[i - 1] == 0 { i - 1 } else { i });
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    if auds.is_empty() {
        return video.iter().map(|p| (p.pts, p.data.clone())).collect();
    }
    let mut used = vec![false; starts.len()];
    let mut out = Vec::with_capacity(auds.len());
    for (n, &a) in auds.iter().enumerate() {
        let end = auds.get(n + 1).copied().unwrap_or(buf.len());
        let k = starts.partition_point(|(off, _)| *off <= a).saturating_sub(1);
        let pts = if !used[k] {
            used[k] = true;
            starts[k].1
        } else {
            None
        };
        out.push((pts, buf[a..end].to_vec()));
    }
    out
}

impl TsDemuxer {
    pub fn feed(&mut self, carry: &mut Vec<u8>, data: &[u8], out: &mut Vec<Pes>) {
        carry.extend_from_slice(data);
        let mut offset = 0;
        while offset < carry.len() && carry[offset] != 0x47 {
            offset += 1;
        }
        while offset + TS_PACKET <= carry.len() {
            if carry[offset] != 0x47 {
                offset += 1;
                continue;
            }
            let pkt: [u8; TS_PACKET] = carry[offset..offset + TS_PACKET].try_into().unwrap();
            self.packet(&pkt, out);
            offset += TS_PACKET;
        }
        carry.drain(..offset);
    }
}

#[derive(Default)]
pub struct AuSplitter {
    buf: Vec<u8>,
    marks: Vec<(usize, Option<u64>, bool)>,
    auds: Vec<usize>,
    scanned: usize,
    aud_mode: Option<bool>,
}

impl AuSplitter {
    pub fn feed(&mut self, pes: Pes, out: &mut Vec<(Option<u64>, Vec<u8>)>) {
        if self.aud_mode.is_none() {
            let d = &pes.data;
            let aud = (d.len() > 4 && d[0] == 0 && d[1] == 0 && d[2] == 0 && d[3] == 1 && d[4] & 0x1F == 9)
                || (d.len() > 3 && d[0] == 0 && d[1] == 0 && d[2] == 1 && d[3] & 0x1F == 9);
            self.aud_mode = Some(aud);
        }
        if self.aud_mode == Some(false) {
            out.push((pes.pts, pes.data));
            return;
        }
        self.marks.push((self.buf.len(), pes.pts, false));
        self.buf.extend_from_slice(&pes.data);
        let mut i = self.scanned.saturating_sub(4);
        while i + 3 < self.buf.len() {
            if self.buf[i] == 0 && self.buf[i + 1] == 0 && self.buf[i + 2] == 1 {
                if self.buf[i + 3] & 0x1F == 9 {
                    let start = if i > 0 && self.buf[i - 1] == 0 { i - 1 } else { i };
                    if self.auds.last() != Some(&start) {
                        self.auds.push(start);
                    }
                }
                i += 3;
            } else {
                i += 1;
            }
        }
        self.scanned = self.buf.len();
        while self.auds.len() >= 2 {
            let (a, b) = (self.auds[0], self.auds[1]);
            out.push((self.take_pts(a), self.buf[a..b].to_vec()));
            self.auds.remove(0);
        }
        self.compact();
    }

    pub fn finish(&mut self, out: &mut Vec<(Option<u64>, Vec<u8>)>) {
        if let Some(&a) = self.auds.first() {
            let pts = self.take_pts(a);
            out.push((pts, self.buf[a..].to_vec()));
        }
        self.buf.clear();
        self.marks.clear();
        self.auds.clear();
        self.scanned = 0;
    }

    fn take_pts(&mut self, at: usize) -> Option<u64> {
        let k = self.marks.partition_point(|(off, _, _)| *off <= at).saturating_sub(1);
        match self.marks.get_mut(k) {
            Some(m) if !m.2 => {
                m.2 = true;
                m.1
            }
            _ => None,
        }
    }

    fn compact(&mut self) {
        let Some(&first) = self.auds.first() else { return };
        if first < 64 * 1024 {
            return;
        }
        self.buf.drain(..first);
        for a in &mut self.auds {
            *a -= first;
        }
        let k = self.marks.partition_point(|(off, _, _)| *off <= first).saturating_sub(1);
        self.marks.drain(..k);
        for m in &mut self.marks {
            m.0 = m.0.saturating_sub(first);
        }
        self.scanned = self.scanned.saturating_sub(first);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disposable_pictures_are_non_reference_slices_only() {
        let non_ref = [0, 0, 0, 1, 0x09, 0xF0, 0, 0, 1, 0x01, 0xAA, 0xBB];
        let reference = [0, 0, 0, 1, 0x09, 0xF0, 0, 0, 1, 0x41, 0xAA, 0xBB];
        let idr = [0, 0, 0, 1, 0x09, 0xF0, 0, 0, 1, 0x65, 0xAA];
        let with_sps = [0, 0, 0, 1, 0x67, 0x42, 0, 0, 1, 0x01, 0xAA];
        let no_slice = [0, 0, 0, 1, 0x09, 0xF0];
        assert!(h264_is_disposable(&non_ref));
        assert!(!h264_is_disposable(&reference));
        assert!(!h264_is_disposable(&idr));
        assert!(!h264_is_disposable(&with_sps));
        assert!(!h264_is_disposable(&no_slice));
    }
}
