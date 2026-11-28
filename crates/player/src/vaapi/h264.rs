use std::sync::Arc;

pub fn nal_units(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = data;
    std::iter::from_fn(move || {
        loop {
            let start = find_start_code(rest)?;
            let body = &rest[start + 3..];
            let end = find_start_code(body).unwrap_or(body.len());
            rest = &body[end..];
            let mut nal = &body[..end];
            while let [head @ .., 0] = nal {
                nal = head;
            }
            if !nal.is_empty() {
                return Some(nal);
            }
        }
    })
}

fn find_start_code(data: &[u8]) -> Option<usize> {
    data.windows(3).position(|w| w == [0, 0, 1])
}

pub struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    bit: u32,
    zeros: u32,
    consumed: usize,
}

type Res<T> = Result<T, String>;

impl<'a> Bits<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0, bit: 0, zeros: 0, consumed: 0 }
    }

    pub fn consumed(&self) -> usize {
        self.consumed
    }

    pub fn bit(&mut self) -> Res<u32> {
        if self.bit == 0 && self.zeros >= 2 && self.data.get(self.pos) == Some(&3) {
            self.pos += 1;
            self.zeros = 0;
        }
        let byte = *self.data.get(self.pos).ok_or("bitstream ended early")?;
        let v = (byte >> (7 - self.bit)) & 1;
        self.bit += 1;
        self.consumed += 1;
        if self.bit == 8 {
            self.bit = 0;
            self.pos += 1;
            self.zeros = if byte == 0 { self.zeros + 1 } else { 0 };
        }
        Ok(v as u32)
    }

    pub fn flag(&mut self) -> Res<bool> {
        Ok(self.bit()? == 1)
    }

    pub fn bits(&mut self, n: u32) -> Res<u32> {
        let mut v = 0;
        for _ in 0..n {
            v = (v << 1) | self.bit()?;
        }
        Ok(v)
    }

    pub fn ue(&mut self) -> Res<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return Err("bad exp-Golomb code".into());
            }
        }
        Ok(((1u64 << zeros) - 1 + self.bits(zeros)? as u64) as u32)
    }

    pub fn se(&mut self) -> Res<i32> {
        let k = self.ue()? as i64;
        Ok(if k % 2 == 1 { (k + 1) / 2 } else { -(k / 2) } as i32)
    }

    pub fn more_rbsp_data(&self) -> bool {
        let Some(last) = self.data.iter().rposition(|&b| b != 0) else { return false };
        let stop_bit = 7 - self.data[last].trailing_zeros();
        (self.pos, self.bit) < (last, stop_bit)
    }
}

const ZIGZAG_4X4: [usize; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];
const ZIGZAG_8X8: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21,
    28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61,
    54, 47, 55, 62, 63,
];
const DEFAULT_4X4_INTRA: [u8; 16] = [6, 13, 13, 20, 20, 20, 28, 28, 28, 28, 32, 32, 32, 37, 37, 42];
const DEFAULT_4X4_INTER: [u8; 16] = [10, 14, 14, 20, 20, 20, 24, 24, 24, 24, 27, 27, 27, 30, 30, 34];
const DEFAULT_8X8_INTRA: [u8; 64] = [
    6, 10, 10, 13, 11, 13, 16, 16, 16, 16, 18, 18, 18, 18, 18, 23, 23, 23, 23, 23, 23, 25, 25, 25, 25, 25, 25, 25, 27,
    27, 27, 27, 27, 27, 27, 27, 29, 29, 29, 29, 29, 29, 29, 31, 31, 31, 31, 31, 31, 33, 33, 33, 33, 33, 36, 36, 36,
    36, 38, 38, 38, 40, 40, 42,
];
const DEFAULT_8X8_INTER: [u8; 64] = [
    9, 13, 13, 15, 13, 15, 17, 17, 17, 17, 19, 19, 19, 19, 19, 21, 21, 21, 21, 21, 21, 22, 22, 22, 22, 22, 22, 22, 24,
    24, 24, 24, 24, 24, 24, 24, 25, 25, 25, 25, 25, 25, 25, 27, 27, 27, 27, 27, 27, 28, 28, 28, 28, 28, 30, 30, 30,
    30, 32, 32, 32, 33, 33, 35,
];

#[derive(Clone, PartialEq)]
pub struct ScalingLists {
    pub l4x4: [[u8; 16]; 6],
    pub l8x8: [[u8; 64]; 2],
}

impl ScalingLists {
    pub const FLAT: Self = Self { l4x4: [[16; 16]; 6], l8x8: [[16; 64]; 2] };
}

fn scaling_list(r: &mut Bits, out: &mut [u8], zigzag: &[usize]) -> Res<bool> {
    let mut last = 8i32;
    let mut next = 8i32;
    for (j, &pos) in zigzag.iter().enumerate() {
        if next != 0 {
            let delta = r.se()?;
            next = (last + delta + 256) % 256;
            if j == 0 && next == 0 {
                return Ok(false);
            }
        }
        let v = if next == 0 { last } else { next };
        out[pos] = v as u8;
        last = v;
    }
    Ok(true)
}

fn raster4(zz: &[u8; 16]) -> [u8; 16] {
    let mut o = [0; 16];
    for (i, &p) in ZIGZAG_4X4.iter().enumerate() {
        o[p] = zz[i];
    }
    o
}

fn raster8(zz: &[u8; 64]) -> [u8; 64] {
    let mut o = [0; 64];
    for (i, &p) in ZIGZAG_8X8.iter().enumerate() {
        o[p] = zz[i];
    }
    o
}

fn read_scaling_lists(r: &mut Bits, count: usize, fallback: Option<&ScalingLists>) -> Res<ScalingLists> {
    let mut m = ScalingLists::FLAT;
    for i in 0..count {
        let present = r.flag()?;
        if i < 6 {
            let default = || if i < 3 { raster4(&DEFAULT_4X4_INTRA) } else { raster4(&DEFAULT_4X4_INTER) };
            if present {
                if !scaling_list(r, &mut m.l4x4[i], &ZIGZAG_4X4)? {
                    m.l4x4[i] = default();
                }
            } else {
                m.l4x4[i] = match (i, fallback) {
                    (0 | 3, Some(f)) => f.l4x4[i],
                    (0 | 3, None) => default(),
                    _ => m.l4x4[i - 1],
                };
            }
        } else {
            let mut scratch = [0u8; 64];
            let k = i - 6;
            let default = || if k % 2 == 0 { raster8(&DEFAULT_8X8_INTRA) } else { raster8(&DEFAULT_8X8_INTER) };
            if present {
                let list = if k < 2 { &mut m.l8x8[k] } else { &mut scratch };
                if !scaling_list(r, list, &ZIGZAG_8X8)? && k < 2 {
                    m.l8x8[k] = default();
                }
            } else if k < 2 {
                m.l8x8[k] = match fallback {
                    Some(f) => f.l8x8[k],
                    None => default(),
                };
            }
        }
    }
    Ok(m)
}

#[derive(Clone, PartialEq)]
pub struct Sps {
    pub id: u32,
    pub profile_idc: u8,
    pub level_idc: u8,
    pub chroma_format_idc: u32,
    pub separate_colour_plane: bool,
    pub bit_depth_luma_minus8: u32,
    pub bit_depth_chroma_minus8: u32,
    pub scaling: Option<ScalingLists>,
    pub log2_max_frame_num: u32,
    pub poc_type: u32,
    pub log2_max_poc_lsb: u32,
    pub delta_pic_order_always_zero: bool,
    pub offset_for_non_ref_pic: i32,
    pub offset_for_top_to_bottom_field: i32,
    pub offset_for_ref_frame: Vec<i32>,
    pub max_num_ref_frames: u32,
    pub gaps_in_frame_num_allowed: bool,
    pub width_mbs: u32,
    pub height_map_units: u32,
    pub frame_mbs_only: bool,
    pub mb_adaptive_frame_field: bool,
    pub direct_8x8_inference: bool,
    pub crop: [u32; 4],
}

impl Sps {
    pub fn parse(rbsp: &[u8]) -> Res<Self> {
        let r = &mut Bits::new(rbsp);
        let profile_idc = r.bits(8)? as u8;
        r.bits(8)?;
        let level_idc = r.bits(8)? as u8;
        let id = r.ue()?;
        if id > 31 {
            return Err("bad SPS id".into());
        }
        let mut s = Sps {
            id,
            profile_idc,
            level_idc,
            chroma_format_idc: 1,
            separate_colour_plane: false,
            bit_depth_luma_minus8: 0,
            bit_depth_chroma_minus8: 0,
            scaling: None,
            log2_max_frame_num: 4,
            poc_type: 0,
            log2_max_poc_lsb: 4,
            delta_pic_order_always_zero: false,
            offset_for_non_ref_pic: 0,
            offset_for_top_to_bottom_field: 0,
            offset_for_ref_frame: Vec::new(),
            max_num_ref_frames: 0,
            gaps_in_frame_num_allowed: false,
            width_mbs: 0,
            height_map_units: 0,
            frame_mbs_only: true,
            mb_adaptive_frame_field: false,
            direct_8x8_inference: false,
            crop: [0; 4],
        };
        if matches!(profile_idc, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135) {
            s.chroma_format_idc = r.ue()?;
            if s.chroma_format_idc == 3 {
                s.separate_colour_plane = r.flag()?;
            }
            s.bit_depth_luma_minus8 = r.ue()?;
            s.bit_depth_chroma_minus8 = r.ue()?;
            r.flag()?;
            if r.flag()? {
                let count = if s.chroma_format_idc == 3 { 12 } else { 8 };
                s.scaling = Some(read_scaling_lists(r, count, None)?);
            }
        }
        s.log2_max_frame_num = r.ue()? + 4;
        s.poc_type = r.ue()?;
        match s.poc_type {
            0 => s.log2_max_poc_lsb = r.ue()? + 4,
            1 => {
                s.delta_pic_order_always_zero = r.flag()?;
                s.offset_for_non_ref_pic = r.se()?;
                s.offset_for_top_to_bottom_field = r.se()?;
                let n = r.ue()?;
                if n > 255 {
                    return Err("bad SPS".into());
                }
                for _ in 0..n {
                    s.offset_for_ref_frame.push(r.se()?);
                }
            }
            2 => {}
            _ => return Err("bad picture order count type".into()),
        }
        if s.log2_max_frame_num > 16 || s.log2_max_poc_lsb > 16 {
            return Err("bad SPS".into());
        }
        s.max_num_ref_frames = r.ue()?;
        s.gaps_in_frame_num_allowed = r.flag()?;
        s.width_mbs = r.ue()? + 1;
        s.height_map_units = r.ue()? + 1;
        s.frame_mbs_only = r.flag()?;
        if !s.frame_mbs_only {
            s.mb_adaptive_frame_field = r.flag()?;
        }
        s.direct_8x8_inference = r.flag()?;
        if r.flag()? {
            let (cx, cy) = (2, 2 * (2 - s.frame_mbs_only as u32));
            s.crop = [r.ue()? * cx, r.ue()? * cx, r.ue()? * cy, r.ue()? * cy];
        }
        if s.max_num_ref_frames > 16 || s.width_mbs > 512 || s.height_mbs() > 512 {
            return Err("unsupported SPS".into());
        }
        Ok(s)
    }

    pub fn height_mbs(&self) -> u32 {
        self.height_map_units * (2 - self.frame_mbs_only as u32)
    }

    pub fn visible_size(&self) -> (u32, u32) {
        let w = (self.width_mbs * 16).saturating_sub(self.crop[0] + self.crop[1]);
        let h = (self.height_mbs() * 16).saturating_sub(self.crop[2] + self.crop[3]);
        (w.max(1), h.max(1))
    }

    pub fn chroma_array_type(&self) -> u32 {
        if self.separate_colour_plane { 0 } else { self.chroma_format_idc }
    }
}

#[derive(Clone)]
pub struct Pps {
    pub id: u32,
    pub sps_id: u32,
    pub entropy_coding_mode: bool,
    pub bottom_field_pic_order_in_frame_present: bool,
    pub num_ref_idx_l0_default_active: u32,
    pub num_ref_idx_l1_default_active: u32,
    pub weighted_pred: bool,
    pub weighted_bipred_idc: u32,
    pub pic_init_qp_minus26: i32,
    pub pic_init_qs_minus26: i32,
    pub chroma_qp_index_offset: i32,
    pub deblocking_filter_control_present: bool,
    pub constrained_intra_pred: bool,
    pub redundant_pic_cnt_present: bool,
    pub transform_8x8_mode: bool,
    pub second_chroma_qp_index_offset: i32,
    pub scaling: ScalingLists,
}

impl Pps {
    pub fn parse(rbsp: &[u8], sps_of: impl Fn(u32) -> Option<Arc<Sps>>) -> Res<Self> {
        let r = &mut Bits::new(rbsp);
        let id = r.ue()?;
        let sps_id = r.ue()?;
        if id > 255 || sps_id > 31 {
            return Err("bad PPS id".into());
        }
        let sps = sps_of(sps_id).ok_or("PPS before its SPS")?;
        let entropy_coding_mode = r.flag()?;
        let bottom_field_pic_order_in_frame_present = r.flag()?;
        if r.ue()? != 0 {
            return Err("slice groups (FMO) are not supported".into());
        }
        let mut p = Pps {
            id,
            sps_id,
            entropy_coding_mode,
            bottom_field_pic_order_in_frame_present,
            num_ref_idx_l0_default_active: r.ue()? + 1,
            num_ref_idx_l1_default_active: r.ue()? + 1,
            weighted_pred: r.flag()?,
            weighted_bipred_idc: r.bits(2)?,
            pic_init_qp_minus26: r.se()?,
            pic_init_qs_minus26: r.se()?,
            chroma_qp_index_offset: r.se()?,
            deblocking_filter_control_present: r.flag()?,
            constrained_intra_pred: r.flag()?,
            redundant_pic_cnt_present: r.flag()?,
            transform_8x8_mode: false,
            second_chroma_qp_index_offset: 0,
            scaling: sps.scaling.clone().unwrap_or(ScalingLists::FLAT),
        };
        p.second_chroma_qp_index_offset = p.chroma_qp_index_offset;
        if p.num_ref_idx_l0_default_active > 32 || p.num_ref_idx_l1_default_active > 32 {
            return Err("bad PPS".into());
        }
        if r.more_rbsp_data() {
            p.transform_8x8_mode = r.flag()?;
            if r.flag()? {
                let count = 6 + if sps.chroma_format_idc == 3 { 6 } else { 2 } * p.transform_8x8_mode as usize;
                p.scaling = read_scaling_lists(r, count, sps.scaling.as_ref())?;
            }
            p.second_chroma_qp_index_offset = r.se()?;
        }
        Ok(p)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SliceType {
    P,
    B,
    I,
    Sp,
    Si,
}

#[derive(Clone, Copy, Debug)]
pub enum ListModification {
    ShortTerm { subtract: bool, abs_diff: u32 },
    LongTerm(u32),
}

#[derive(Clone, Copy, Debug)]
pub enum Mmco {
    UnmarkShort(u32),
    UnmarkLong(u32),
    ShortToLong { diff: u32, idx: u32 },
    MaxLongIdx(u32),
    UnmarkAll,
    CurrentToLong(u32),
}

#[derive(Clone, Default)]
pub struct PredWeights {
    pub luma_log2_denom: u32,
    pub chroma_log2_denom: u32,
    pub luma_flag: [bool; 2],
    pub chroma_flag: [bool; 2],
    pub luma: [Vec<(i16, i16)>; 2],
    pub chroma: [Vec<[(i16, i16); 2]>; 2],
}

pub struct SliceHeader {
    pub nal_ref_idc: u32,
    pub idr: bool,
    pub first_mb: u32,
    pub slice_type: SliceType,
    pub frame_num: u32,
    pub poc_lsb: u32,
    pub delta_poc_bottom: i32,
    pub delta_poc: [i32; 2],
    pub redundant_pic_cnt: u32,
    pub direct_spatial_mv_pred: bool,
    pub num_ref_idx_active: [u32; 2],
    pub modifications: [Vec<ListModification>; 2],
    pub weights: Option<PredWeights>,
    pub long_term_reference: bool,
    pub mmcos: Option<Vec<Mmco>>,
    pub cabac_init_idc: u32,
    pub slice_qp_delta: i32,
    pub disable_deblocking_filter_idc: u32,
    pub slice_alpha_c0_offset_div2: i32,
    pub slice_beta_offset_div2: i32,
    pub header_bits: usize,
}

impl SliceHeader {
    pub fn has_mmco5(&self) -> bool {
        self.mmcos.as_ref().is_some_and(|m| m.iter().any(|m| matches!(m, Mmco::UnmarkAll)))
    }

    pub fn parse(
        nal: &[u8],
        sps_of: impl Fn(u32) -> Option<Arc<Sps>>,
        pps_of: impl Fn(u32) -> Option<Arc<Pps>>,
    ) -> Res<(Self, Arc<Sps>, Arc<Pps>)> {
        let nal_ref_idc = (nal[0] >> 5) as u32 & 3;
        let idr = nal[0] & 0x1f == 5;
        let r = &mut Bits::new(&nal[1..]);
        let first_mb = r.ue()?;
        let slice_type = match r.ue()? % 5 {
            0 => SliceType::P,
            1 => SliceType::B,
            2 => SliceType::I,
            3 => SliceType::Sp,
            _ => SliceType::Si,
        };
        let pps_id = r.ue()?;
        let pps = pps_of(pps_id).ok_or("slice before its PPS")?;
        let sps = sps_of(pps.sps_id).ok_or("slice before its SPS")?;
        if sps.separate_colour_plane {
            r.bits(2)?;
        }
        let frame_num = r.bits(sps.log2_max_frame_num)?;
        if !sps.frame_mbs_only && r.flag()? {
            return Err("interlaced (field) pictures are not supported".into());
        }
        if idr {
            r.ue()?;
        }
        let (mut poc_lsb, mut delta_poc_bottom, mut delta_poc) = (0, 0, [0, 0]);
        if sps.poc_type == 0 {
            poc_lsb = r.bits(sps.log2_max_poc_lsb)?;
            if pps.bottom_field_pic_order_in_frame_present {
                delta_poc_bottom = r.se()?;
            }
        }
        if sps.poc_type == 1 && !sps.delta_pic_order_always_zero {
            delta_poc[0] = r.se()?;
            if pps.bottom_field_pic_order_in_frame_present {
                delta_poc[1] = r.se()?;
            }
        }
        let redundant_pic_cnt = if pps.redundant_pic_cnt_present { r.ue()? } else { 0 };
        let b = slice_type == SliceType::B;
        let direct_spatial_mv_pred = b && r.flag()?;
        let mut num_ref_idx_active = [pps.num_ref_idx_l0_default_active, pps.num_ref_idx_l1_default_active];
        let inter = matches!(slice_type, SliceType::P | SliceType::Sp | SliceType::B);
        if inter && r.flag()? {
            num_ref_idx_active[0] = r.ue()? + 1;
            if b {
                num_ref_idx_active[1] = r.ue()? + 1;
            }
        }
        if !inter {
            num_ref_idx_active = [0, 0];
        } else if !b {
            num_ref_idx_active[1] = 0;
        }
        if num_ref_idx_active.iter().any(|&n| n > 32) {
            return Err("bad slice header".into());
        }
        let mut modifications = [Vec::new(), Vec::new()];
        for list in 0..if b { 2 } else if inter { 1 } else { 0 } {
            if r.flag()? {
                loop {
                    let m = match r.ue()? {
                        0 => ListModification::ShortTerm { subtract: true, abs_diff: r.ue()? + 1 },
                        1 => ListModification::ShortTerm { subtract: false, abs_diff: r.ue()? + 1 },
                        2 => ListModification::LongTerm(r.ue()?),
                        3 => break,
                        _ => return Err("bad ref_pic_list_modification".into()),
                    };
                    if modifications[list].len() > 32 {
                        return Err("bad ref_pic_list_modification".into());
                    }
                    modifications[list].push(m);
                }
            }
        }
        let weights = if (pps.weighted_pred && matches!(slice_type, SliceType::P | SliceType::Sp))
            || (pps.weighted_bipred_idc == 1 && b)
        {
            let mut w = PredWeights { luma_log2_denom: r.ue()?, ..Default::default() };
            let chroma = sps.chroma_array_type() != 0;
            if chroma {
                w.chroma_log2_denom = r.ue()?;
            }
            if w.luma_log2_denom > 7 || w.chroma_log2_denom > 7 {
                return Err("bad pred_weight_table".into());
            }
            let (ld, cd) = (1i16 << w.luma_log2_denom, 1i16 << w.chroma_log2_denom);
            for list in 0..if b { 2 } else { 1 } {
                for _ in 0..num_ref_idx_active[list] {
                    if r.flag()? {
                        w.luma_flag[list] = true;
                        w.luma[list].push((r.se()? as i16, r.se()? as i16));
                    } else {
                        w.luma[list].push((ld, 0));
                    }
                    let mut c = [(cd, 0), (cd, 0)];
                    if chroma && r.flag()? {
                        w.chroma_flag[list] = true;
                        for c in &mut c {
                            *c = (r.se()? as i16, r.se()? as i16);
                        }
                    }
                    w.chroma[list].push(c);
                }
            }
            Some(w)
        } else {
            None
        };
        let mut long_term_reference = false;
        let mut mmcos = None;
        if nal_ref_idc != 0 {
            if idr {
                r.flag()?;
                long_term_reference = r.flag()?;
            } else if r.flag()? {
                let mut ops = Vec::new();
                loop {
                    let op = match r.ue()? {
                        0 => break,
                        1 => Mmco::UnmarkShort(r.ue()?),
                        2 => Mmco::UnmarkLong(r.ue()?),
                        3 => Mmco::ShortToLong { diff: r.ue()?, idx: r.ue()? },
                        4 => Mmco::MaxLongIdx(r.ue()?),
                        5 => Mmco::UnmarkAll,
                        6 => Mmco::CurrentToLong(r.ue()?),
                        _ => return Err("bad dec_ref_pic_marking".into()),
                    };
                    if ops.len() > 66 {
                        return Err("bad dec_ref_pic_marking".into());
                    }
                    ops.push(op);
                }
                mmcos = Some(ops);
            }
        }
        let cabac_init_idc = if pps.entropy_coding_mode && !matches!(slice_type, SliceType::I | SliceType::Si) {
            r.ue()?
        } else {
            0
        };
        let slice_qp_delta = r.se()?;
        if matches!(slice_type, SliceType::Sp | SliceType::Si) {
            if slice_type == SliceType::Sp {
                r.flag()?;
            }
            r.se()?;
        }
        let (mut disable_deblocking_filter_idc, mut alpha, mut beta) = (0, 0, 0);
        if pps.deblocking_filter_control_present {
            disable_deblocking_filter_idc = r.ue()?;
            if disable_deblocking_filter_idc != 1 {
                alpha = r.se()?;
                beta = r.se()?;
            }
        }
        let header_bits = r.consumed() + 8;
        Ok((
            SliceHeader {
                nal_ref_idc,
                idr,
                first_mb,
                slice_type,
                frame_num,
                poc_lsb,
                delta_poc_bottom,
                delta_poc,
                redundant_pic_cnt,
                direct_spatial_mv_pred,
                num_ref_idx_active,
                modifications,
                weights,
                long_term_reference,
                mmcos,
                cabac_init_idc,
                slice_qp_delta,
                disable_deblocking_filter_idc,
                slice_alpha_c0_offset_div2: alpha,
                slice_beta_offset_div2: beta,
                header_bits,
            },
            sps,
            pps,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_annex_b() {
        let data = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 4, 0, 0];
        let units: Vec<&[u8]> = nal_units(&data).collect();
        assert_eq!(units, vec![&[0x67, 1, 2][..], &[0x68, 3][..], &[0x65, 4][..]]);
    }

    #[test]
    fn skips_emulation_prevention() {
        let mut r = Bits::new(&[0, 0, 3, 1, 0x80]);
        assert_eq!(r.bits(16).unwrap(), 0);
        assert_eq!(r.bits(8).unwrap(), 1);
        assert_eq!(r.consumed(), 24);
        assert!(!r.more_rbsp_data());
    }

    #[test]
    fn exp_golomb() {
        let bytes = [0b1010_0110, 0b0100_0010, 0b1000_0000];
        let mut r = Bits::new(&bytes);
        assert_eq!((0..5).map(|_| r.ue().unwrap()).collect::<Vec<_>>(), vec![0, 1, 2, 3, 4]);
        let mut r = Bits::new(&bytes);
        assert_eq!((0..5).map(|_| r.se().unwrap()).collect::<Vec<_>>(), vec![0, 1, -1, 2, -2]);
    }

    #[test]
    fn parses_twitch_parameter_sets() {
        let sps = [
            0x64, 0x00, 0x2a, 0xac, 0x2c, 0xa5, 0x01, 0xe0, 0x08, 0x9f, 0x97, 0x01, 0x6a, 0x02, 0x02, 0x02, 0x80, 0x00,
            0x01, 0xf4, 0x00, 0x00, 0xea, 0x60, 0x70, 0x00, 0x00, 0x0f, 0x42, 0x40, 0x00, 0x01, 0xe8, 0x48, 0x37, 0x79,
            0x70, 0x50,
        ];
        let s = Arc::new(Sps::parse(&sps).unwrap());
        assert_eq!((s.profile_idc, s.level_idc), (100, 42));
        assert_eq!((s.width_mbs, s.height_mbs()), (120, 68));
        assert_eq!(s.visible_size(), (1920, 1080));
        assert_eq!(s.chroma_format_idc, 1);
        assert!(s.frame_mbs_only && s.scaling.is_none());
        let p = Pps::parse(&[0xeb, 0x8f, 0x2c], |_| Some(s.clone())).unwrap();
        assert!(p.entropy_coding_mode && p.transform_8x8_mode);
        assert!(p.scaling == ScalingLists::FLAT);
    }
}
