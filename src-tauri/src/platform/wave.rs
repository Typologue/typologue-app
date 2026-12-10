pub(super) const MAX_WAVE_BYTES: usize = 4 * 1024 * 1024;
pub(super) const WAVE_HEADER_BYTES: usize = 44;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub(super) fn normalize_wave(mut bytes: Vec<u8>) -> Option<Vec<u8>> {
    const STREAMED_RIFF: u32 = 0x7fff_f024;
    const STREAMED_DATA: u32 = 0x7fff_f000;
    if !(WAVE_HEADER_BYTES + 2..=MAX_WAVE_BYTES).contains(&bytes.len())
        || bytes.len() % 2 != 0
        || &bytes[..4] != b"RIFF"
        || &bytes[8..24] != b"WAVEfmt \x10\0\0\0\x01\0\x01\0"
        || &bytes[32..40] != b"\x02\0\x10\0data"
    {
        return None;
    }
    let number = |offset| u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
    let rate = number(24);
    let riff_length = (bytes.len() - 8) as u32;
    let data_length = (bytes.len() - WAVE_HEADER_BYTES) as u32;
    let header_sizes = (number(4), number(40));
    if !(8_000..=48_000).contains(&rate)
        || number(28) != rate * 2
        || (header_sizes != (riff_length, data_length)
            && header_sizes != (STREAMED_RIFF, STREAMED_DATA))
    {
        return None;
    }
    bytes[4..8].copy_from_slice(&riff_length.to_le_bytes());
    bytes[40..44].copy_from_slice(&data_length.to_le_bytes());
    Some(bytes)
}

pub(super) fn has_pcm_variation(bytes: &[u8]) -> bool {
    let Some(data) = bytes.get(WAVE_HEADER_BYTES..) else {
        return false;
    };
    let mut samples = data.chunks_exact(2);
    samples
        .next()
        .is_some_and(|first| samples.any(|sample| sample != first))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn streamed_pcm_header_is_normalized_and_malformed_audio_rejected() {
        let mut wave = b"RIFF\x24\xf0\xff\x7fWAVEfmt \x10\0\0\0\x01\0\x01\0\x22\x56\0\0\x44\xac\0\0\x02\0\x10\0data\0\xf0\xff\x7f\x2a\0".to_vec();
        let playable = normalize_wave(wave.clone()).unwrap();
        assert_eq!(playable[4..8], [38, 0, 0, 0]);
        assert_eq!(playable[40..44], [2, 0, 0, 0]);
        assert_eq!(playable[44..], [42, 0]);
        assert_eq!(normalize_wave(playable.clone()), Some(playable));
        wave[22] = 2;
        assert!(normalize_wave(wave).is_none());
    }

    #[test]
    fn neural_wave_requires_a_varying_signal() {
        let mut wave = crate::platform::mono_pcm_wave_header(22_050, 6).to_vec();
        assert!(!has_pcm_variation(&wave));
        wave.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        assert!(!has_pcm_variation(&wave));
        wave[WAVE_HEADER_BYTES..].copy_from_slice(&[5, 0, 5, 0, 5, 0]);
        assert!(!has_pcm_variation(&wave));
        wave[WAVE_HEADER_BYTES + 4] = 8;
        assert!(has_pcm_variation(&wave));
    }
}
