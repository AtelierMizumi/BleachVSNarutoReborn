//! Audio backend whose observable state depends only on the number of simulated ticks.
//!
//! BVN reads `SoundChannel.position` before calling `Math.random()` (fighter voices), so a sound
//! card running a few milliseconds ahead would shift the shared random sequence and desync the
//! match. Here the real mixer is output only: everything the game can read comes from the ticks.

use std::sync::atomic::{AtomicBool, Ordering};

use cpal::SampleFormat;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use ruffle_core::FloatDuration;
use ruffle_core::backend::audio::{
    AudioBackend, AudioMixer, DecodeError, RegisterError, SoundHandle, SoundInstanceHandle,
    SoundStreamInfo, SoundTransform, Substream, swf,
};
use ruffle_core::tag_utils::SwfSlice;
use slotmap::SlotMap;

use crate::RuntimeError;

const TICK_MS: f64 = 1000.0 / 60.0;
/// `SoundInfo` in/out points are always expressed in 44.1 kHz sample frames.
const SOUND_INFO_RATE: f64 = 44_100.0;

static MUTED: AtomicBool = AtomicBool::new(false);

/// Sends silence to the sound card from now on. The game still plays and mixes every sound, so
/// tests keep exercising the audio path without making noise.
pub fn set_muted(muted: bool) {
    MUTED.store(muted, Ordering::Relaxed);
}

/// Replaces mixed samples with silence while muted.
fn apply_mute<T: Default + Clone>(out: &mut [T]) {
    if MUTED.load(Ordering::Relaxed) {
        out.fill(T::default());
    }
}

struct Instance {
    output: SoundInstanceHandle,
    started_tick: u64,
    begin_ms: f64,
    /// Length of one pass and number of passes; `None` for timeline streams, which the owning
    /// clip stops itself.
    passes: Option<(f64, u32)>,
}

pub struct SyncAudioBackend {
    mixer: AudioMixer,
    /// Keeps the `cpal` stream alive; absent when there is no audio device.
    output: Option<cpal::Stream>,
    instances: SlotMap<SoundInstanceHandle, Instance>,
    tick: u64,
}

impl SyncAudioBackend {
    /// Backend with identical game-visible behaviour but nothing audible.
    pub fn silent(mixer: AudioMixer) -> Self {
        Self { mixer, output: None, instances: SlotMap::with_key(), tick: 0 }
    }

    pub fn with_output(mixer: AudioMixer, output: cpal::Stream) -> Self {
        Self { output: Some(output), ..Self::silent(mixer) }
    }

    /// Plays through the default output device, or silently when there is none. Both variants
    /// behave identically as far as the game can tell.
    pub fn open_default() -> Self {
        match open_output() {
            Ok(backend) => backend,
            Err(err) => {
                tracing::warn!("no audio output ({err}); playing silently");
                Self::silent(AudioMixer::new(2, 48_000))
            }
        }
    }

    fn track(
        &mut self,
        output: SoundInstanceHandle,
        begin_ms: f64,
        passes: Option<(f64, u32)>,
    ) -> SoundInstanceHandle {
        self.instances.insert(Instance { output, started_tick: self.tick, begin_ms, passes })
    }
}

fn open_output() -> Result<SyncAudioBackend, RuntimeError> {
    let audio_err = |e: &dyn std::fmt::Display| RuntimeError::Audio(e.to_string());
    let device = cpal::default_host()
        .default_output_device()
        .ok_or_else(|| RuntimeError::Audio("no audio output device available".into()))?;
    let supported = device.default_output_config().map_err(|e| audio_err(&e))?;
    let format = supported.sample_format();
    let config = cpal::StreamConfig::from(supported);
    let channels = u8::try_from(config.channels)
        .map_err(|_| RuntimeError::Audio("too many output channels".into()))?;
    let mixer = AudioMixer::new(channels, config.sample_rate.0);
    let proxy = mixer.proxy();
    let on_error = |err| tracing::warn!("audio stream error: {err}");
    let stream = match format {
        SampleFormat::F32 => device.build_output_stream(
            &config,
            move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
                proxy.mix::<f32>(out);
                apply_mute(out);
            },
            on_error,
            None,
        ),
        SampleFormat::I16 => device.build_output_stream(
            &config,
            move |out: &mut [i16], _: &cpal::OutputCallbackInfo| {
                proxy.mix::<i16>(out);
                apply_mute(out);
            },
            on_error,
            None,
        ),
        other => return Err(RuntimeError::Audio(format!("unsupported sample format {other:?}"))),
    }
    .map_err(|e| audio_err(&e))?;
    stream.play().map_err(|e| audio_err(&e))?;
    Ok(SyncAudioBackend::with_output(mixer, stream))
}

impl AudioBackend for SyncAudioBackend {
    fn play(&mut self) {
        if let Some(stream) = &self.output {
            let _ = stream.play();
        }
    }

    fn pause(&mut self) {
        if let Some(stream) = &self.output {
            let _ = stream.pause();
        }
    }

    fn register_sound(&mut self, sound: &swf::Sound) -> Result<SoundHandle, RegisterError> {
        self.mixer.register_sound(sound)
    }

    fn register_mp3(&mut self, data: &[u8]) -> Result<SoundHandle, DecodeError> {
        self.mixer.register_mp3(data)
    }

    fn start_sound(
        &mut self,
        sound: SoundHandle,
        settings: &swf::SoundInfo,
    ) -> Result<SoundInstanceHandle, DecodeError> {
        let output = self.mixer.start_sound(sound, settings)?;
        let full_ms = self.mixer.get_sound_duration(sound).map_or(0.0, |d| d.as_millis());
        let to_ms = |frames: u32| f64::from(frames) * 1000.0 / SOUND_INFO_RATE;
        let begin_ms = settings.in_sample.map_or(0.0, to_ms).min(full_ms);
        let end_ms = settings.out_sample.map_or(full_ms, to_ms).clamp(begin_ms, full_ms);
        let loops = u32::from(settings.num_loops.max(1));
        Ok(self.track(output, begin_ms, Some((end_ms - begin_ms, loops))))
    }

    fn start_stream(
        &mut self,
        clip_data: SwfSlice,
        handle: &swf::SoundStreamHead,
    ) -> Result<SoundInstanceHandle, DecodeError> {
        let output = self.mixer.start_stream(clip_data, handle)?;
        Ok(self.track(output, 0.0, None))
    }

    fn start_substream(
        &mut self,
        stream_data: Substream,
        stream_info: &SoundStreamInfo,
    ) -> Result<SoundInstanceHandle, DecodeError> {
        let output = self.mixer.start_substream(stream_data, stream_info)?;
        Ok(self.track(output, 0.0, None))
    }

    fn stop_sound(&mut self, sound: SoundInstanceHandle) {
        if let Some(instance) = self.instances.remove(sound) {
            self.mixer.stop_sound(instance.output);
        }
    }

    fn stop_all_sounds(&mut self) {
        self.instances.clear();
        self.mixer.stop_all_sounds();
    }

    fn get_sound_position(&self, instance: SoundInstanceHandle) -> Option<f64> {
        let inst = self.instances.get(instance)?;
        let elapsed = (self.tick - inst.started_tick) as f64 * TICK_MS;
        match inst.passes {
            None => Some(elapsed),
            Some((pass_ms, loops)) => {
                (elapsed < pass_ms * f64::from(loops)).then_some(inst.begin_ms + elapsed % pass_ms)
            }
        }
    }

    fn get_sound_duration(&self, sound: SoundHandle) -> Option<FloatDuration> {
        self.mixer.get_sound_duration(sound)
    }

    fn get_sound_size(&self, sound: SoundHandle) -> Option<u32> {
        self.mixer.get_sound_size(sound)
    }

    fn get_sound_format(&self, sound: SoundHandle) -> Option<&swf::SoundFormat> {
        self.mixer.get_sound_format(sound)
    }

    fn set_sound_transform(&mut self, instance: SoundInstanceHandle, transform: SoundTransform) {
        if let Some(inst) = self.instances.get(instance) {
            self.mixer.set_sound_transform(inst.output, transform);
        }
    }

    fn get_sound_peak(&mut self, _instance: SoundInstanceHandle) -> Option<[f32; 2]> {
        Some([0.0, 0.0])
    }

    /// Called once per `Player::tick`, which the runtime drives at a fixed 60 Hz.
    fn tick(&mut self) {
        self.tick += 1;
        // The output side may finish earlier or later; drop whatever the game considers over.
        let ended: Vec<_> = self
            .instances
            .keys()
            .filter(|key| self.get_sound_position(*key).is_none())
            .collect();
        for key in ended {
            // Let the mixer play out its own tail instead of cutting it.
            self.instances.remove(key);
        }
    }

    fn volume(&self) -> f32 {
        self.mixer.volume()
    }

    fn set_volume(&mut self, volume: f32) {
        self.mixer.set_volume(volume);
    }

    fn get_sample_history(&self) -> [[f32; 2]; 1024] {
        [[0.0; 2]; 1024]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muting_silences_mixed_samples() {
        let mut out = [0.5f32, -0.25];
        apply_mute(&mut out);
        assert_eq!(out, [0.5, -0.25]);
        set_muted(true);
        apply_mute(&mut out);
        set_muted(false);
        assert_eq!(out, [0.0, 0.0]);
    }
}
