use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub struct Variant {
    pub name: String,
    pub group: String,
    pub url: String,
    pub bandwidth: u64,
    pub resolution: Option<(u32, u32)>,
    pub frame_rate: Option<f32>,
    pub codecs: String,
}

impl Variant {
    pub fn is_audio_only(&self) -> bool {
        self.group == "audio_only" || self.resolution.is_none()
    }

    pub fn resolution_string(&self) -> Option<String> {
        self.resolution.map(|(w, h)| format!("{w}x{h}"))
    }
}

pub fn parse_attributes(s: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let s = match s.find(':') {
        Some(i) if s.starts_with('#') => &s[i + 1..],
        _ => s,
    };
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let key_start = i;
        while i < bytes.len() && bytes[i] != b'=' && bytes[i] != b',' {
            i += 1;
        }
        let key = s[key_start..i].trim().to_string();
        if i >= bytes.len() || bytes[i] == b',' {
            i += 1;
            continue;
        }
        i += 1;
        let value;
        if i < bytes.len() && bytes[i] == b'"' {
            i += 1;
            let vs = i;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            value = s[vs..i.min(s.len())].to_string();
            i += 1;
            while i < bytes.len() && bytes[i] != b',' {
                i += 1;
            }
        } else {
            let vs = i;
            while i < bytes.len() && bytes[i] != b',' {
                i += 1;
            }
            value = s[vs..i].to_string();
        }
        i += 1;
        if !key.is_empty() {
            out.insert(key, value);
        }
    }
    out
}

pub fn parse_master(text: &str, base_url: &str) -> Vec<Variant> {
    let mut names: HashMap<String, String> = HashMap::new();
    let mut variants = Vec::new();
    let lines: Vec<&str> = text.lines().map(|l| l.trim()).collect();
    for line in &lines {
        if line.starts_with("#EXT-X-MEDIA:") {
            let attrs = parse_attributes(line);
            if let (Some(group), Some(name)) = (attrs.get("GROUP-ID"), attrs.get("NAME")) {
                names.insert(group.clone(), name.clone());
            }
        }
    }
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.starts_with("#EXT-X-STREAM-INF:") {
            let attrs = parse_attributes(line);
            let mut j = i + 1;
            while j < lines.len() && (lines[j].is_empty() || lines[j].starts_with('#')) {
                j += 1;
            }
            if j < lines.len() {
                let group = attrs.get("VIDEO").cloned().unwrap_or_default();
                let resolution = attrs.get("RESOLUTION").and_then(|r| {
                    let (w, h) = r.split_once('x')?;
                    Some((w.parse().ok()?, h.parse().ok()?))
                });
                let name = names.get(&group).cloned().unwrap_or_else(|| {
                    resolution
                        .map(|(_, h)| format!("{h}p"))
                        .unwrap_or_else(|| group.clone())
                });
                variants.push(Variant {
                    name,
                    group,
                    url: resolve_url(base_url, lines[j]),
                    bandwidth: attrs
                        .get("BANDWIDTH")
                        .and_then(|b| b.parse().ok())
                        .unwrap_or(0),
                    resolution,
                    frame_rate: attrs.get("FRAME-RATE").and_then(|f| f.parse().ok()),
                    codecs: attrs.get("CODECS").cloned().unwrap_or_default(),
                });
                i = j;
            }
        }
        i += 1;
    }
    variants
}

#[derive(Clone, Debug)]
pub struct Segment {
    pub url: String,
    pub duration: f64,
    pub title: String,
    pub program_date_time: Option<f64>,
    pub discontinuity: bool,
    pub prefetch: bool,
    pub muted: bool,
    pub start: f64,
    pub fmp4: bool,
    pub map: Option<String>,
}

impl Segment {
    pub fn is_live_content(&self) -> bool {
        self.title.contains("live") || self.title.is_empty()
    }
}

#[derive(Clone, Debug, Default)]
pub struct MediaPlaylist {
    pub target_duration: f64,
    pub media_sequence: u64,
    pub segments: Vec<Segment>,
    pub end_list: bool,
    pub has_init_map: bool,
}

impl MediaPlaylist {
    pub fn total_duration(&self) -> f64 {
        self.segments
            .iter()
            .filter(|s| !s.prefetch)
            .map(|s| s.duration)
            .sum()
    }

    pub fn muted_ranges(&self) -> Vec<(f64, f64)> {
        let mut out: Vec<(f64, f64)> = Vec::new();
        for seg in self.segments.iter().filter(|s| !s.prefetch && s.muted && s.duration > 0.0) {
            let start = seg.start;
            let end = seg.start + seg.duration;
            if let Some(last) = out.last_mut() {
                if start <= last.1 + 0.05 {
                    last.1 = last.1.max(end);
                    continue;
                }
            }
            out.push((start, end));
        }
        out
    }
}

pub fn is_muted_url(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let file = path.rsplit('/').next().unwrap_or(path);
    let stem = match file.rfind('.') {
        Some(dot) => &file[..dot],
        None => file,
    };
    stem.ends_with("-muted")
}

pub fn parse_media(text: &str, base_url: &str) -> MediaPlaylist {
    let mut pl = MediaPlaylist {
        target_duration: 2.0,
        ..Default::default()
    };
    let mut pending_duration: Option<(f64, String)> = None;
    let mut pending_pdt: Option<f64> = None;
    let mut pending_disc = false;
    let mut start = 0.0;
    let mut last_pdt_end: Option<f64> = None;
    let mut map_active = false;
    let mut map_url: Option<String> = None;
    let is_mp4 = |url: &str| url.split('?').next().is_some_and(|p| p.ends_with(".mp4") || p.ends_with(".m4s"));
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(v) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            pl.target_duration = v.parse().unwrap_or(2.0);
        } else if let Some(v) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            pl.media_sequence = v.parse().unwrap_or(0);
        } else if line.starts_with("#EXT-X-ENDLIST") {
            pl.end_list = true;
        } else if line.starts_with("#EXT-X-MAP") {
            pl.has_init_map = true;
            map_active = true;
            map_url = parse_attributes(line).get("URI").map(|u| resolve_url(base_url, u));
        } else if line.starts_with("#EXT-X-DISCONTINUITY") && !line.contains("SEQUENCE") {
            pending_disc = true;
            map_active = false;
        } else if let Some(v) = line.strip_prefix("#EXT-X-PROGRAM-DATE-TIME:") {
            pending_pdt = parse_iso8601(v);
        } else if let Some(v) = line.strip_prefix("#EXTINF:") {
            let (dur, title) = v.split_once(',').unwrap_or((v, ""));
            pending_duration = Some((dur.trim().parse().unwrap_or(0.0), title.to_string()));
        } else if let Some(v) = line.strip_prefix("#EXT-X-TWITCH-PREFETCH:") {
            let dur = pl.target_duration.min(2.0);
            let pdt = last_pdt_end;
            let url = resolve_url(base_url, v);
            pl.segments.push(Segment {
                fmp4: map_active || is_mp4(&url),
                map: map_url.clone().filter(|_| map_active),
                muted: false,
                url,
                duration: dur,
                title: "live".into(),
                program_date_time: pdt,
                discontinuity: false,
                prefetch: true,
                start,
            });
            start += dur;
            last_pdt_end = pdt.map(|p| p + dur);
        } else if !line.starts_with('#') {
            let (duration, title) = pending_duration.take().unwrap_or((0.0, String::new()));
            let pdt = pending_pdt.take();
            let url = resolve_url(base_url, line);
            pl.segments.push(Segment {
                fmp4: map_active || is_mp4(&url),
                map: map_url.clone().filter(|_| map_active),
                muted: is_muted_url(&url),
                url,
                duration,
                title,
                program_date_time: pdt,
                discontinuity: std::mem::take(&mut pending_disc),
                prefetch: false,
                start,
            });
            start += duration;
            last_pdt_end = pdt.map(|p| p + duration);
        }
    }
    pl
}

pub fn resolve_url(base: &str, relative: &str) -> String {
    let relative = relative.trim();
    if relative.starts_with("http://") || relative.starts_with("https://") {
        return relative.to_string();
    }
    match url::Url::parse(base).and_then(|b| b.join(relative)) {
        Ok(u) => u.to_string(),
        Err(_) => relative.to_string(),
    }
}

pub fn parse_iso8601(s: &str) -> Option<f64> {
    chrono::DateTime::parse_from_rfc3339(s.trim())
        .ok()
        .map(|dt| dt.timestamp_millis() as f64 / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes() {
        let a = parse_attributes(
            r#"#EXT-X-STREAM-INF:BANDWIDTH=8534030,RESOLUTION=1920x1080,CODECS="avc1.64002A,mp4a.40.2",VIDEO="chunked",FRAME-RATE=60.000"#,
        );
        assert_eq!(a["BANDWIDTH"], "8534030");
        assert_eq!(a["CODECS"], "avc1.64002A,mp4a.40.2");
        assert_eq!(a["VIDEO"], "chunked");
        assert_eq!(a["FRAME-RATE"], "60.000");
    }

    #[test]
    fn media() {
        let text = "#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXT-X-MEDIA-SEQUENCE:10\n#EXT-X-PROGRAM-DATE-TIME:2024-01-01T00:00:00.000Z\n#EXTINF:2.000,live\nhttps://a/1.ts\n#EXTINF:2.000,Amazon|123\nhttps://a/2.ts\n#EXT-X-TWITCH-PREFETCH:https://a/3.ts\n";
        let pl = parse_media(text, "https://a/index.m3u8");
        assert_eq!(pl.segments.len(), 3);
        assert!(pl.segments[0].is_live_content());
        assert!(!pl.segments[1].is_live_content());
        assert!(pl.segments[2].prefetch);
    }

    #[test]
    fn muted_ranges_coalesce_ts_and_fmp4() {
        let text = "\
#EXTM3U
#EXT-X-TARGETDURATION:10
#EXTINF:10.000,
0.ts
#EXTINF:10.000,
1-muted.ts
#EXTINF:10.000,
2-muted.ts
#EXTINF:10.000,
3-unmuted.ts
#EXTINF:10.000,
4-muted.mp4?token=abc
#EXTINF:5.500,
5-muted.m4s
#EXTINF:10.000,
6.mp4
";
        let pl = parse_media(text, "https://cdn.example/index-muted-ABC/index-muted-ABC.m3u8");
        assert!(!pl.segments[0].muted);
        assert!(pl.segments[1].muted);
        assert!(pl.segments[2].muted);
        assert!(!pl.segments[3].muted);
        assert!(pl.segments[4].muted);
        assert!(pl.segments[5].muted);
        assert!(!pl.segments[6].muted);
        assert_eq!(pl.muted_ranges(), vec![(10.0, 30.0), (40.0, 55.5)]);
    }
}
