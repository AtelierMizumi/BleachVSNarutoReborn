use bvn_protocol::AudioChunkPacket;
use bvn_runtime::audio::chunk_frame_counts;
use bvn_runtime::sync_audio::SyncAudioBackend;
use ruffle_core::backend::audio::{AudioBackend, AudioMixer, SoundHandle, swf};

/// One second of silent uncompressed mono 16-bit audio at 22050 Hz.
fn register_one_second(audio: &mut SyncAudioBackend, pcm: &[u8]) -> SoundHandle {
    audio
        .register_sound(&swf::Sound {
            id: 1,
            format: swf::SoundFormat {
                compression: swf::AudioCompression::Uncompressed,
                sample_rate: 22050,
                is_stereo: false,
                is_16_bit: true,
            },
            num_samples: 22050,
            data: pcm,
        })
        .unwrap()
}

fn info(num_loops: u16) -> swf::SoundInfo {
    swf::SoundInfo {
        event: swf::SoundEvent::Start,
        in_sample: None,
        out_sample: None,
        num_loops,
        envelope: None,
    }
}

fn backend() -> SyncAudioBackend {
    SyncAudioBackend::silent(AudioMixer::new(2, 48000))
}

#[test]
fn position_follows_ticks_and_not_the_sound_card() {
    let pcm = vec![0u8; 44100];
    let mut audio = backend();
    let sound = register_one_second(&mut audio, &pcm);
    let inst = audio.start_sound(sound, &info(1)).unwrap();
    assert_eq!(audio.get_sound_position(inst), Some(0.0));
    for _ in 0..30 {
        audio.tick();
    }
    // Nothing ever pulled samples from the mixer, yet half a second of game time has passed.
    let pos = audio.get_sound_position(inst).unwrap();
    assert!((pos - 500.0).abs() < 1e-6, "{pos}");
}

#[test]
fn sound_ends_exactly_when_its_duration_elapses() {
    let pcm = vec![0u8; 44100];
    let mut audio = backend();
    let sound = register_one_second(&mut audio, &pcm);
    let once = audio.start_sound(sound, &info(1)).unwrap();
    let twice = audio.start_sound(sound, &info(2)).unwrap();
    for _ in 0..61 {
        audio.tick();
    }
    assert_eq!(audio.get_sound_position(once), None);
    let looped = audio.get_sound_position(twice).unwrap();
    assert!(looped < 100.0, "second loop restarts the position, got {looped}");
    for _ in 0..60 {
        audio.tick();
    }
    assert_eq!(audio.get_sound_position(twice), None);
}

#[test]
fn stopping_a_sound_removes_only_that_instance() {
    let pcm = vec![0u8; 44100];
    let mut audio = backend();
    let sound = register_one_second(&mut audio, &pcm);
    let a = audio.start_sound(sound, &info(1)).unwrap();
    let b = audio.start_sound(sound, &info(1)).unwrap();
    audio.stop_sound(a);
    assert_eq!(audio.get_sound_position(a), None);
    assert!(audio.get_sound_position(b).is_some());
    audio.stop_all_sounds();
    assert_eq!(audio.get_sound_position(b), None);
}

#[test]
fn hardware_measurements_are_hidden_from_the_game() {
    let pcm = vec![0u8; 44100];
    let mut audio = backend();
    let sound = register_one_second(&mut audio, &pcm);
    let inst = audio.start_sound(sound, &info(1)).unwrap();
    assert_eq!(audio.get_sound_peak(inst), Some([0.0, 0.0]));
    assert!(audio.get_sample_history().iter().all(|s| *s == [0.0, 0.0]));
}

fn chunk(sample_rate: u32, channels: u8, bytes: usize) -> AudioChunkPacket {
    AudioChunkPacket { seq: 0, sample_rate, channels, pcm_i16_le: vec![0; bytes] }
}

#[test]
fn hostile_audio_chunks_are_rejected_before_resampling() {
    assert_eq!(chunk_frame_counts(&chunk(48000, 2, 3840), 48000), Some((2, 960, 960)));
    assert_eq!(chunk_frame_counts(&chunk(1, 2, 3840), 48000), None);
    assert_eq!(chunk_frame_counts(&chunk(0, 2, 3840), 48000), None);
    assert_eq!(chunk_frame_counts(&chunk(48000, 0, 3840), 48000), None);
    assert_eq!(chunk_frame_counts(&chunk(48000, 2, 50_000_000), 48000), None);
}
