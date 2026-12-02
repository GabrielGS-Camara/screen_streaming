//! Small H.264 Annex-B helpers: NAL unit iteration and making sure every
//! keyframe carries its SPS/PPS (a viewer that joins — or recovers from
//! loss — at a keyframe can only decode it if the parameter sets come with
//! it; not every hardware encoder repeats them reliably).

const NAL_IDR: u8 = 5;
const NAL_SPS: u8 = 7;
const NAL_PPS: u8 = 8;

/// Iterates over the NAL units of an Annex-B buffer (start codes removed).
pub fn nal_units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut units = Vec::with_capacity(starts.len());
    for (n, &start) in starts.iter().enumerate() {
        let mut end = starts.get(n + 1).map(|&next| next - 3).unwrap_or(data.len());
        // A 4-byte start code leaves one extra zero at the end of the
        // previous unit; trailing zeros are never part of a NAL unit.
        while end > start && data[end - 1] == 0 {
            end -= 1;
        }
        if end > start {
            units.push(&data[start..end]);
        }
    }
    units
}

fn nal_type(unit: &[u8]) -> u8 {
    unit.first().map(|b| b & 0x1f).unwrap_or(0)
}

pub fn contains_idr(data: &[u8]) -> bool {
    nal_units(data).iter().any(|u| nal_type(u) == NAL_IDR)
}

/// Remembers the latest SPS/PPS seen and re-inserts them in front of any
/// IDR access unit that arrives without them.
#[derive(Default)]
pub struct ParameterSets {
    sps: Option<Vec<u8>>,
    pps: Option<Vec<u8>>,
}

impl ParameterSets {
    pub fn process(&mut self, access_unit: Vec<u8>) -> Vec<u8> {
        let units = nal_units(&access_unit);
        let (mut has_sps, mut has_pps, mut has_idr) = (false, false, false);
        for unit in &units {
            match nal_type(unit) {
                NAL_SPS => {
                    has_sps = true;
                    self.sps = Some(unit.to_vec());
                }
                NAL_PPS => {
                    has_pps = true;
                    self.pps = Some(unit.to_vec());
                }
                NAL_IDR => has_idr = true,
                _ => {}
            }
        }
        if !has_idr || (has_sps && has_pps) {
            return access_unit;
        }
        let mut out = Vec::with_capacity(access_unit.len() + 64);
        if !has_sps {
            if let Some(sps) = &self.sps {
                out.extend_from_slice(&[0, 0, 0, 1]);
                out.extend_from_slice(sps);
            }
        }
        if !has_pps {
            if let Some(pps) = &self.pps {
                out.extend_from_slice(&[0, 0, 0, 1]);
                out.extend_from_slice(pps);
            }
        }
        out.extend_from_slice(&access_unit);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_three_and_four_byte_start_codes() {
        let data = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 4, 5];
        let units = nal_units(&data);
        assert_eq!(units, vec![&[0x67, 1, 2][..], &[0x68, 3][..], &[0x65, 4, 5][..]]);
        assert!(contains_idr(&data));
    }

    #[test]
    fn prepends_cached_parameter_sets_to_bare_idr() {
        let mut ps = ParameterSets::default();
        let first = vec![0, 0, 0, 1, 0x67, 9, 0, 0, 0, 1, 0x68, 8, 0, 0, 0, 1, 0x65, 7];
        assert_eq!(ps.process(first.clone()), first);
        let bare_idr = vec![0, 0, 0, 1, 0x65, 6];
        let fixed = ps.process(bare_idr);
        let types: Vec<u8> = nal_units(&fixed).iter().map(|u| u[0] & 0x1f).collect();
        assert_eq!(types, vec![7, 8, 5]);
        let p_frame = vec![0, 0, 0, 1, 0x41, 1];
        assert_eq!(ps.process(p_frame.clone()), p_frame);
    }
}
