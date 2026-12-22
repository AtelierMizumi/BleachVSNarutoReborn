use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use bvn_protocol::AudioChunkPacket;
use cpal::SampleFormat;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use crossbeam_channel::Sender;
use ruffle_core::backend::audio::{
    AudioBackend, AudioMixer, DecodeError, RegisterError, SoundHandle, SoundInstanceHandle,
    SoundStreamInfo, SoundTransform, swf,
};
use ruffle_core::impl_audio_mixer_backend;

use crate::RuntimeError;

pub type AudioTap = Arc<Mutex<Option<Sender<AudioChunkPacket>>>>;

/// `AudioBackend` outputting Ruffle audio locally via `cpal` while optionally
/// teeing ~20 ms PCM chunks to a P2P stream channel for Host-Stream play.
pub struct TeeCpalAudioBackend {
    _device: cpal::Device,
    _config: cpal::StreamConfig,
    stream: cpal::Stream,
    mixer: AudioMixer,
}

impl TeeCpalAudioBackend {
    pub fn new(tap: AudioTap) -> Result<Self, RuntimeError> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| RuntimeError::Audio("no audio output device available".into()))?;
        let supported = device
            .default_output_config()
            .map_err(|e| RuntimeError::Audio(e.to_string()))?;
        let sample_format = supported.sample_format();
        let config = cpal::StreamConfig::from(supported);
        let sample_rate = config.sample_rate.0;
        let channels = config.channels.min(u8::MAX as u16) as u8;
        let device_name = device.name().unwrap_or_else(|_| "default".into());
        tracing::info!(
            device = %device_name,
            sample_rate,
            channels,
            format = ?sample_format,
            "audio output initialized"
        );

        let mixer = AudioMixer::new(channels, sample_rate);
        let proxy = mixer.proxy();
        let chunk_target_bytes = ((sample_rate as usize / 50).max(256)) * channels as usize * 2;
        let mut pcm_accum: Vec<u8> = Vec::with_capacity(chunk_target_bytes * 2);
        let mut seq: u32 = 0;

        let err_fn = |err| tracing::warn!("audio stream error: {err}");

        let stream = match sample_format {
            SampleFormat::F32 => device.build_output_stream(
                &config,
                move |buffer: &mut [f32], _| {
                    proxy.mix::<f32>(buffer);
                    if let Ok(guard) = tap.try_lock()
                        && let Some(tx) = guard.as_ref()
                    {
                        for &s in buffer.iter() {
                            let clamped = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                            pcm_accum.extend_from_slice(&clamped.to_le_bytes());
                        }
                        flush_audio_chunks(
                            tx,
                            &mut pcm_accum,
                            chunk_target_bytes,
                            sample_rate,
                            channels,
                            &mut seq,
                        );
                    } else if !pcm_accum.is_empty() {
                        pcm_accum.clear();
                    }
                },
                err_fn,
                None,
            ),
            SampleFormat::I16 => device.build_output_stream(
                &config,
                move |buffer: &mut [i16], _| {
                    proxy.mix::<i16>(buffer);
                    if let Ok(guard) = tap.try_lock()
                        && let Some(tx) = guard.as_ref()
                    {
                        for &s in buffer.iter() {
                            pcm_accum.extend_from_slice(&s.to_le_bytes());
                        }
                        flush_audio_chunks(
                            tx,
                            &mut pcm_accum,
                            chunk_target_bytes,
                            sample_rate,
                            channels,
                            &mut seq,
                        );
                    } else if !pcm_accum.is_empty() {
                        pcm_accum.clear();
                    }
                },
                err_fn,
                None,
            ),
            SampleFormat::U16 => device.build_output_stream(
                &config,
                move |buffer: &mut [u16], _| {
                    let mut i16_buf = vec![0i16; buffer.len()];
                    proxy.mix::<i16>(&mut i16_buf);
                    for (dst, &src) in buffer.iter_mut().zip(i16_buf.iter()) {
                        *dst = (src as i32 + 32768) as u16;
                    }
                    if let Ok(guard) = tap.try_lock()
                        && let Some(tx) = guard.as_ref()
                    {
                        for &s in &i16_buf {
                            pcm_accum.extend_from_slice(&s.to_le_bytes());
                        }
                        flush_audio_chunks(
                            tx,
                            &mut pcm_accum,
                            chunk_target_bytes,
                            sample_rate,
                            channels,
                            &mut seq,
                        );
                    } else if !pcm_accum.is_empty() {
                        pcm_accum.clear();
                    }
                },
                err_fn,
                None,
            ),
            other => {
                return Err(RuntimeError::Audio(format!(
                    "unsupported audio sample format {other:?}"
                )));
            }
        }
        .map_err(|e| RuntimeError::Audio(e.to_string()))?;

        stream
            .play()
            .map_err(|e| RuntimeError::Audio(e.to_string()))?;

        Ok(Self {
            _device: device,
            _config: config,
            stream,
            mixer,
        })
    }
}

fn flush_audio_chunks(
    tx: &Sender<AudioChunkPacket>,
    accum: &mut Vec<u8>,
    target_bytes: usize,
    sample_rate: u32,
    channels: u8,
    seq: &mut u32,
) {
    while accum.len() >= target_bytes {
        let chunk: Vec<u8> = accum.drain(..target_bytes).collect();
        let pkt = AudioChunkPacket {
            seq: *seq,
            sample_rate,
            channels,
            pcm_i16_le: chunk,
        };
        *seq = seq.wrapping_add(1);
        let _ = tx.try_send(pkt);
    }
}

impl AudioBackend for TeeCpalAudioBackend {
    impl_audio_mixer_backend!(mixer);

    fn play(&mut self) {
        let _ = self.stream.play();
    }

    fn pause(&mut self) {
        let _ = self.stream.pause();
    }
}

/// Guest-side low-latency `cpal` jitter-buffered PCM player for streamed audio.
struct RemoteAudioState {
    queue: VecDeque<f32>,
    scratch: Vec<f32>,
    last_seq: Option<u32>,
}

pub struct RemoteAudioPlayer {
    _stream: cpal::Stream,
    state: Arc<Mutex<RemoteAudioState>>,
    device_sample_rate: u32,
    device_channels: usize,
    max_buffer_samples: usize,
}

impl RemoteAudioPlayer {
    pub fn new() -> Result<Self, RuntimeError> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| RuntimeError::Audio("no audio output device available".into()))?;
        let supported = device
            .default_output_config()
            .map_err(|e| RuntimeError::Audio(e.to_string()))?;
        let sample_format = supported.sample_format();
        let config = cpal::StreamConfig::from(supported);
        let device_sample_rate = config.sample_rate.0;
        let device_channels = config.channels as usize;
        let device_name = device.name().unwrap_or_else(|_| "default".into());
        tracing::info!(
            device = %device_name,
            sample_rate = device_sample_rate,
            channels = device_channels,
            "remote audio player initialized"
        );
        // Cap jitter buffer at ~75 ms to keep game SFX tight under WAN jitter.
        let max_buffer_samples = ((device_sample_rate as usize * 3) / 40).max(1024) * device_channels;
        let state = Arc::new(Mutex::new(RemoteAudioState {
            queue: VecDeque::with_capacity(max_buffer_samples),
            scratch: Vec::with_capacity(2048),
            last_seq: None,
        }));
        let state_cb = Arc::clone(&state);
        let err_fn = |err| tracing::warn!("remote audio error: {err}");

        let stream = match sample_format {
            SampleFormat::F32 => device.build_output_stream(
                &config,
                move |out: &mut [f32], _| {
                    fill_from_queue(&state_cb, out, |s| s);
                },
                err_fn,
                None,
            ),
            SampleFormat::I16 => device.build_output_stream(
                &config,
                move |out: &mut [i16], _| {
                    fill_from_queue(&state_cb, out, |s| (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16);
                },
                err_fn,
                None,
            ),
            SampleFormat::U16 => device.build_output_stream(
                &config,
                move |out: &mut [u16], _| {
                    fill_from_queue(&state_cb, out, |s| {
                        ((s.clamp(-1.0, 1.0) * i16::MAX as f32) + 32768.0) as u16
                    });
                },
                err_fn,
                None,
            ),
            other => {
                return Err(RuntimeError::Audio(format!(
                    "unsupported remote audio format {other:?}"
                )));
            }
        }
        .map_err(|e| RuntimeError::Audio(e.to_string()))?;

        stream
            .play()
            .map_err(|e| RuntimeError::Audio(e.to_string()))?;

        Ok(Self {
            _stream: stream,
            state,
            device_sample_rate,
            device_channels,
            max_buffer_samples,
        })
    }

    pub fn push_chunk(&self, chunk: &AudioChunkPacket) {
        let Some((src_channels, src_frames, dst_frames)) =
            chunk_frame_counts(chunk, self.device_sample_rate)
        else {
            return;
        };

        let Ok(mut st) = self.state.lock() else {
            return;
        };
        let is_newer = st
            .last_seq
            .is_none_or(|prev| chunk.seq.wrapping_sub(prev) < 0x8000_0000);
        if !is_newer {
            return;
        }
        st.last_seq = Some(chunk.seq);

        st.scratch.clear();
        for pair in chunk.pcm_i16_le.as_chunks::<2>().0 {
            let sample = i16::from_le_bytes([pair[0], pair[1]]) as f32 / i16::MAX as f32;
            st.scratch.push(sample);
        }

        for df in 0..dst_frames {
            let src_pos = if dst_frames == src_frames {
                df as f32
            } else {
                df as f32 * (src_frames as f32 / dst_frames as f32)
            };
            let idx0 = (src_pos as usize).min(src_frames - 1);
            let idx1 = (idx0 + 1).min(src_frames - 1);
            let frac = src_pos - idx0 as f32;

            for ch in 0..self.device_channels {
                let s_ch = ch % src_channels;
                let a = st.scratch[idx0 * src_channels + s_ch];
                let b = st.scratch[idx1 * src_channels + s_ch];
                st.queue.push_back(a + (b - a) * frac);
            }
        }

        if st.queue.len() > self.max_buffer_samples {
            let overflow = st.queue.len() - self.max_buffer_samples;
            st.queue.drain(..overflow);
        }
    }

    pub fn clear(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.queue.clear();
            st.last_seq = None;
        }
    }
}

/// Validates a peer-supplied chunk and returns `(channels, source frames, output frames)`.
///
/// The peer controls every field, so the resampled size must be bounded before anything is
/// allocated: a tiny `sample_rate` would otherwise expand a small packet into gigabytes.
pub fn chunk_frame_counts(chunk: &AudioChunkPacket, device_rate: u32) -> Option<(usize, usize, usize)> {
    let channels = chunk.channels as usize;
    if !(8_000..=192_000).contains(&chunk.sample_rate) || !(1..=8).contains(&channels) {
        return None;
    }
    let src_frames = chunk.pcm_i16_le.len() / (2 * channels);
    // Host chunks are ~20 ms; anything beyond half a second is malformed.
    if src_frames == 0 || src_frames > chunk.sample_rate as usize / 2 {
        return None;
    }
    let dst = (src_frames as u64 * device_rate as u64 / chunk.sample_rate as u64).max(1);
    Some((channels, src_frames, dst as usize))
}

fn fill_from_queue<T: Default + Copy, F: Fn(f32) -> T>(
    state: &Arc<Mutex<RemoteAudioState>>,
    out: &mut [T],
    convert: F,
) {
    if let Ok(mut st) = state.try_lock() {
        for slot in out.iter_mut() {
            *slot = match st.queue.pop_front() {
                Some(s) => convert(s),
                None => T::default(),
            };
        }
    } else {
        out.fill(T::default());
    }
}
