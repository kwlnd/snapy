//! H.264 in MP4 through the Media Foundation sink writer: the GPU's encoder
//! when there is one, Windows' software encoder otherwise.

use std::path::Path;

use anyhow::{Context, Result};
use windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVEncCommonQuality, CODECAPI_AVEncCommonRateControlMode, IMFAttributes, IMFByteStream, IMFMediaType,
    IMFSinkWriter, MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
    MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_VIDEO_NOMINAL_RANGE,
    MF_MT_YUV_MATRIX, MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_VERSION, MFCreateAttributes, MFCreateMediaType,
    MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL, MFMediaType_Video, MFNominalRange_16_235,
    MFSTARTUP_LITE, MFShutdown, MFStartup, MFVideoFormat_H264, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
    MFVideoTransferMatrix_BT601, MFVideoTransferMatrix_BT709, eAVEncCommonRateControlMode_Quality, eAVEncH264VProfile_High,
    MFAudioFormat_AAC, MFAudioFormat_PCM, MFMediaType_Audio, MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
};
use super::audio::{CHANNELS, RATE};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::HSTRING;

/// COM + Media Foundation for the current thread, for as long as it lives.
pub struct MediaFoundation;

impl MediaFoundation {
    pub fn start() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().context("COM")?;
            if let Err(err) = MFStartup(MF_VERSION, MFSTARTUP_LITE) {
                CoUninitialize();
                return Err(err).context("Media Foundation");
            }
        }
        Ok(Self)
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

fn pack(hi: u32, lo: u32) -> u64 {
    (hi as u64) << 32 | lo as u64
}

fn attributes(n: u32) -> Result<IMFAttributes> {
    let mut attrs = None;
    unsafe { MFCreateAttributes(&mut attrs, n)? };
    attrs.context("MFCreateAttributes")
}

fn video_type(subtype: &windows::core::GUID, width: u32, height: u32, fps: u32) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pack(width, height))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        let matrix = if super::grab::matrix_for(width, height) == super::grab::BT709 {
            MFVideoTransferMatrix_BT709
        } else {
            MFVideoTransferMatrix_BT601
        };
        t.SetUINT32(&MF_MT_YUV_MATRIX, matrix.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(t)
    }
}

/// AAC at 160 kbit/s (the AAC encoder takes 96, 128, 160 or 192).
const AAC_BYTES_PER_SECOND: u32 = 20_000;

fn audio_type(subtype: &windows::core::GUID) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS)?;
        Ok(t)
    }
}

pub struct Encoder {
    writer: IMFSinkWriter,
    stream: u32,
    /// The AAC stream, when the recording has sound.
    audio: Option<u32>,
    len: usize,
}

impl Encoder {
    /// Needs [`MediaFoundation`] on this thread. Tries the GPU encoder first;
    /// with `audio`, an AAC track too (without it, if no attempt with it works).
    pub fn new(path: &Path, width: u32, height: u32, fps: u32, audio: bool) -> Result<Self> {
        let mut last = None;
        for sound in if audio { &[true, false][..] } else { &[false][..] } {
            for hardware in [true, false] {
                for tuned in [true, false] {
                    match Self::create(path, width, height, fps, hardware, tuned, *sound) {
                        Ok(encoder) => {
                            log::info!("recording {width}×{height} @ {fps} with the {} encoder{}", if hardware { "GPU" } else { "software" }, if *sound { " and sound" } else { "" });
                            return Ok(encoder);
                        }
                        Err(err) => {
                            log::warn!("encoder (hardware {hardware}, quality mode {tuned}, sound {sound}): {err:#}");
                            last = Some(err);
                        }
                    }
                }
            }
        }
        Err(last.expect("at least one attempt"))
    }

    /// Whether the file gets a sound track.
    pub fn has_audio(&self) -> bool {
        self.audio.is_some()
    }

    #[allow(clippy::too_many_arguments)]
    fn create(path: &Path, width: u32, height: u32, fps: u32, hardware: bool, tuned: bool, sound: bool) -> Result<Self> {
        unsafe {
            let attrs = attributes(1)?;
            attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, hardware as u32)?;
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path.as_os_str()), None::<&IMFByteStream>, &attrs)?;

            // Screen content: about 0.1 bit per pixel, used as the target when the
            // encoder has no quality mode.
            let bitrate = ((width as f64 * height as f64 * fps as f64) * 0.1).clamp(1.5e6, 40e6) as u32;
            let output = video_type(&MFVideoFormat_H264, width, height, fps)?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
            output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            let stream = writer.AddStream(&output)?;

            let input = video_type(&MFVideoFormat_NV12, width, height, fps)?;
            input.SetUINT32(&MF_MT_DEFAULT_STRIDE, width)?;
            let params = if tuned {
                // Constant quality: still screens cost almost nothing, motion stays sharp.
                let p = attributes(2)?;
                p.SetUINT32(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_Quality.0 as u32)?;
                p.SetUINT32(&CODECAPI_AVEncCommonQuality, 70)?;
                Some(p)
            } else {
                None
            };
            writer.SetInputMediaType(stream, &input, params.as_ref())?;
            let audio = if sound {
                let output = audio_type(&MFAudioFormat_AAC)?;
                output.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, AAC_BYTES_PER_SECOND)?;
                let index = writer.AddStream(&output)?;
                let input = audio_type(&MFAudioFormat_PCM)?;
                input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 2 * CHANNELS)?;
                input.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 2 * CHANNELS * RATE)?;
                writer.SetInputMediaType(index, &input, None)?;
                Some(index)
            } else {
                None
            };
            writer.BeginWriting()?;
            Ok(Self { writer, stream, audio, len: (width * height * 3 / 2) as usize })
        }
    }

    /// One NV12 frame; times are in 100 ns units.
    pub fn write(&mut self, nv12: &[u8], time: i64, duration: i64) -> Result<()> {
        anyhow::ensure!(nv12.len() >= self.len, "frame is too small");
        unsafe {
            let buffer = MFCreateMemoryBuffer(self.len as u32)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            std::ptr::copy_nonoverlapping(nv12.as_ptr(), data, self.len);
            buffer.Unlock()?;
            buffer.SetCurrentLength(self.len as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(time)?;
            sample.SetSampleDuration(duration)?;
            self.writer.WriteSample(self.stream, &sample)?;
        }
        Ok(())
    }

    /// Interleaved 16-bit stereo at `RATE`; `time` in 100 ns units.
    pub fn write_audio(&mut self, pcm: &[i16], time: i64) -> Result<()> {
        let Some(stream) = self.audio else { return Ok(()) };
        if pcm.is_empty() {
            return Ok(());
        }
        let bytes = pcm.len() * 2;
        let frames = (pcm.len() / CHANNELS as usize) as i64;
        unsafe {
            let buffer = MFCreateMemoryBuffer(bytes as u32)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            std::ptr::copy_nonoverlapping(pcm.as_ptr() as *const u8, data, bytes);
            buffer.Unlock()?;
            buffer.SetCurrentLength(bytes as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(time)?;
            sample.SetSampleDuration(frames * 10_000_000 / RATE as i64)?;
            self.writer.WriteSample(stream, &sample)?;
        }
        Ok(())
    }

    /// Flushes the encoder and writes the MP4 index.
    pub fn finish(self) -> Result<()> {
        unsafe { self.writer.Finalize()? };
        Ok(())
    }
}
