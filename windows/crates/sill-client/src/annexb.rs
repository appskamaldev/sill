//! A host's video as a decoder takes it: kind 0's parameter sets (VPS, SPS, PPS) and kind 1's
//! access units (NAL units with a `nal_unit_header_length`-byte big-endian length each) become
//! Annex-B (start codes), the parameter sets before every keyframe. A frame that does not parse
//! (a length past the end) is `None`: the viewer drops it and asks for a keyframe.

use sill_wire::ParameterSets;

const START: [u8; 4] = [0, 0, 0, 1];

pub fn frame(ps: Option<&ParameterSets>, au: &[u8], keyframe: bool) -> Option<Vec<u8>> {
    let n = ps.map_or(4, |p| p.nal_unit_header_length as usize);
    if !(1..=4).contains(&n) {
        return None;
    }
    let mut out = Vec::with_capacity(au.len() + 64);
    if keyframe {
        for s in &ps?.sets {
            out.extend_from_slice(&START);
            out.extend_from_slice(s);
        }
    }
    let mut at = 0;
    while at < au.len() {
        let len = au.get(at..at + n)?.iter().fold(0usize, |v, &b| (v << 8) | b as usize);
        at += n;
        let nal = au.get(at..at + len)?;
        if nal.is_empty() {
            return None;
        }
        out.extend_from_slice(&START);
        out.extend_from_slice(nal);
        at += len;
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ps() -> ParameterSets {
        ParameterSets { nal_unit_header_length: 4, sets: vec![vec![0x40, 1], vec![0x42, 1], vec![0x44, 1]] }
    }

    #[test]
    fn a_keyframe_gets_the_parameter_sets_and_start_codes() {
        let au = [0, 0, 0, 3, 0x26, 1, 9, 0, 0, 0, 2, 0x02, 1];
        let out = frame(Some(&ps()), &au, true).unwrap();
        assert_eq!(
            out,
            [
                0, 0, 0, 1, 0x40, 1, 0, 0, 0, 1, 0x42, 1, 0, 0, 0, 1, 0x44, 1, 0, 0, 0, 1, 0x26, 1, 9, 0, 0, 0, 1,
                0x02, 1
            ]
        );
        assert_eq!(frame(Some(&ps()), &au[7..], false).unwrap(), [0, 0, 0, 1, 0x02, 1]);
    }

    #[test]
    fn a_broken_frame_or_a_keyframe_without_parameter_sets_is_none() {
        assert_eq!(frame(Some(&ps()), &[0, 0, 0, 9, 1], false), None, "a length past the end");
        assert_eq!(frame(None, &[0, 0, 0, 1, 0x26], true), None, "no parameter sets yet");
        assert_eq!(frame(Some(&ps()), &[], false), None);
        assert_eq!(frame(Some(&ps()), &[0, 0, 0, 0], false), None, "an empty NAL");
    }
}
