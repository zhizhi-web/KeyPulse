//! 运行 / 停止提示音：首次播放时在内存生成极短 PCM WAV，使用 PlaySoundW 异步播放。
//! 不写临时文件，SoundBank 常驻 App 内保证异步播放期间缓冲区有效；关闭音效时立即释放。

use std::ptr::null_mut;

use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

const SAMPLE_RATE: u32 = 44100;
const AMPLITUDE: f32 = 0.22;

pub struct SoundBank {
    // 提示音缓冲按需生成：关闭音效时立即释放，常驻内存不再占着两段 WAV 数据。
    start: Option<Vec<u8>>,
    stop: Option<Vec<u8>>,
}

impl SoundBank {
    pub fn new() -> Self {
        Self { start: None, stop: None }
    }

    pub fn play_start(&mut self, enabled: bool) {
        if !enabled {
            return;
        }
        let wav = self.start.get_or_insert_with(|| build_wav(&[(1046.5, 55), (1318.5, 75)]));
        play(wav);
    }

    pub fn play_stop(&mut self, enabled: bool) {
        if !enabled {
            return;
        }
        let wav = self.stop.get_or_insert_with(|| build_wav(&[(880.0, 60), (659.25, 90)]));
        play(wav);
    }

    /// 关闭音效时先停止播放（保证 PlaySoundW 不再引用缓冲），再释放音频数据。
    pub fn set_enabled(&mut self, enabled: bool) {
        if !enabled {
            Self::stop_playback();
            self.start = None;
            self.stop = None;
        }
    }

    pub fn stop_playback() {
        unsafe {
            PlaySoundW(std::ptr::null(), null_mut(), 0);
        }
    }
}

impl Drop for SoundBank {
    fn drop(&mut self) {
        // 先停止异步播放再释放 WAV 缓冲，避免播放线程仍引用已释放内存
        Self::stop_playback();
    }
}

fn play(wav: &[u8]) {
    if wav.is_empty() {
        return;
    }
    unsafe {
        PlaySoundW(
            wav.as_ptr() as *const u16,
            null_mut(),
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

fn build_wav(notes: &[(f32, u32)]) -> Vec<u8> {
    let total_samples: usize = notes
        .iter()
        .map(|(_, ms)| (*ms as usize * SAMPLE_RATE as usize + 500) / 1000)
        .sum();
    let data_len = total_samples * 2;
    let mut out = Vec::with_capacity(44 + data_len);

    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_len as u32).to_le_bytes());

    for &(freq, ms) in notes {
        let count = (ms as usize * SAMPLE_RATE as usize + 500) / 1000;
        let dur = count.max(1) as f32;
        let attack = (SAMPLE_RATE as f32 * 0.003).max(1.0);
        let release = (SAMPLE_RATE as f32 * 0.006).max(1.0);
        for i in 0..count {
            let t = i as f32;
            let env_in = (t / attack).min(1.0);
            let env_out = ((dur - 1.0 - t) / release).clamp(0.0, 1.0);
            // 轻微的尾部衰减，让音色更短促轻快
            let decay = 0.78 + 0.22 * (1.0 - t / dur);
            let env = env_in * env_out * decay;
            let phase = 2.0 * std::f32::consts::PI * freq * t / SAMPLE_RATE as f32;
            let sample = (phase.sin() * AMPLITUDE * env * i16::MAX as f32).round() as i16;
            out.extend_from_slice(&sample.to_le_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_headers_are_valid() {
        let wav = build_wav(&[(880.0, 20)]);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[36..40], b"data");
        let data_len = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
        assert_eq!(wav.len(), 44 + data_len);
        assert_eq!(data_len % 2, 0);
        assert!(data_len > 0);
        // 首尾采样接近静音，避免爆音
        let first = i16::from_le_bytes([wav[44], wav[45]]);
        let last = i16::from_le_bytes([wav[wav.len() - 2], wav[wav.len() - 1]]);
        assert_eq!(first, 0);
        assert!(last.abs() < 500);
    }
}