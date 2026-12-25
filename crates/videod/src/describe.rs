//! What a video's file holds, for showing its details: read from its header alone,
//! so it needs no decoder.

use protocol::video::{PictureInfo, TrackInfo};
use symphonia::core::codecs::CodecParameters;
use symphonia::core::codecs::audio::AudioCodecId;
use symphonia::core::codecs::audio::well_known::*;
use symphonia::core::codecs::subtitle::SubtitleCodecId;
use symphonia::core::codecs::subtitle::well_known::*;
use symphonia::core::formats::Track;

use crate::source::{HLG, PQ};
use crate::stream::Codec;

/// The picture's codec, profile, bit depth and range, from its decoder
/// configuration `record` (`avcC`, `hvcC`). The size and rate aren't in it.
pub fn picture(codec: Codec, record: &[u8]) -> PictureInfo {
    match codec {
        Codec::H264 => h264(record),
        Codec::H265 => hevc(record),
    }
}

fn h264(record: &[u8]) -> PictureInfo {
    let idc = record.get(1).copied();
    let profile = idc.and_then(|p| match p {
        66 => Some("Baseline"),
        77 => Some("Main"),
        88 => Some("Extended"),
        100 => Some("High"),
        110 => Some("High 10"),
        122 => Some("High 4:2:2"),
        244 => Some("High 4:4:4 Predictive"),
        _ => None,
    });
    // The profiles up to High have eight bits a sample; the others say in the SPS.
    let bit_depth = idc.filter(|p| matches!(p, 66 | 77 | 88 | 100)).map(|_| 8);
    PictureInfo {
        codec: Some("h264".into()),
        profile: profile.map(Into::into),
        bit_depth,
        // HDR takes ten bits.
        range: bit_depth.map(|_| "SDR".into()),
        ..PictureInfo::default()
    }
}

fn hevc(record: &[u8]) -> PictureInfo {
    let sps = hevc::Config::read(record).ok().and_then(|c| {
        let is_sps = |u: &&Vec<u8>| hevc::nal::Header::of(u).is_ok_and(|h| h.kind == hevc::nal::SPS);
        hevc::Sps::read(c.units.iter().find(is_sps)?).ok()
    });
    let profile = sps.as_ref().and_then(|s| match s.profile {
        1 => Some("Main"),
        2 => Some("Main 10"),
        3 => Some("Main Still Picture"),
        4 => Some("Rext"),
        _ => None,
    });
    PictureInfo {
        codec: Some("hevc".into()),
        profile: profile.map(Into::into),
        bit_depth: sps.as_ref().map(|s| s.depth_luma.into()),
        range: sps.as_ref().and_then(range).map(Into::into),
        ..PictureInfo::default()
    }
}

/// `SDR`, or which HDR. Ten bits that don't say how they're to be read may be either.
fn range(sps: &hevc::Sps) -> Option<&'static str> {
    match sps.colour.transfer {
        PQ => Some("HDR10"),
        HLG => Some("HLG"),
        2 if sps.depth_luma > 8 => None,
        _ => Some("SDR"),
    }
}

/// A sound or subtitle track, whichever `track` is.
pub fn track(track: &Track) -> TrackInfo {
    let (codec, channels) = match &track.codec_params {
        Some(CodecParameters::Audio(a)) => {
            (sound_codec(a.codec), a.channels.as_ref().and_then(|c| u32::try_from(c.count()).ok()))
        }
        Some(CodecParameters::Subtitle(s)) => (subtitle_codec(s.codec), None),
        _ => (None, None),
    };
    TrackInfo {
        language: track.language.clone().filter(|l| !l.is_empty() && l != "und"),
        codec: codec.map(Into::into),
        channels: channels.filter(|&n| n > 0),
        title: None,
    }
}

/// A codec by the name Jellyfin (ffmpeg) has for it.
fn sound_codec(id: AudioCodecId) -> Option<&'static str> {
    Some(match id {
        CODEC_ID_AAC => "aac",
        CODEC_ID_MP1 => "mp1",
        CODEC_ID_MP2 => "mp2",
        CODEC_ID_MP3 => "mp3",
        CODEC_ID_AC3 => "ac3",
        CODEC_ID_EAC3 => "eac3",
        CODEC_ID_DCA => "dts",
        CODEC_ID_TRUEHD => "truehd",
        CODEC_ID_FLAC => "flac",
        CODEC_ID_ALAC => "alac",
        CODEC_ID_OPUS => "opus",
        CODEC_ID_VORBIS => "vorbis",
        CODEC_ID_PCM_S16LE => "pcm_s16le",
        CODEC_ID_PCM_S16BE => "pcm_s16be",
        CODEC_ID_PCM_S24LE => "pcm_s24le",
        CODEC_ID_PCM_S24BE => "pcm_s24be",
        _ => return None,
    })
}

fn subtitle_codec(id: SubtitleCodecId) -> Option<&'static str> {
    Some(match id {
        CODEC_ID_TEXT_UTF8 | CODEC_ID_SRT => "subrip",
        CODEC_ID_SSA => "ssa",
        CODEC_ID_ASS => "ass",
        CODEC_ID_WEBVTT => "webvtt",
        CODEC_ID_MOV_TEXT => "mov_text",
        CODEC_ID_VOBSUB => "dvdsub",
        CODEC_ID_HDMV_PGS => "pgssub",
        CODEC_ID_DVBSUB => "dvbsub",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn h264_says_its_profile_and_only_the_depth_it_must_have() {
        let p = h264(&[1, 100, 0, 40]);
        assert_eq!(
            (p.profile.as_deref(), p.bit_depth, p.range.as_deref()),
            (Some("High"), Some(8), Some("SDR"))
        );
        let p = h264(&[1, 110, 0, 40]);
        assert_eq!((p.profile.as_deref(), p.bit_depth, p.range), (Some("High 10"), None, None));
        assert_eq!(h264(&[]).codec.as_deref(), Some("h264"));
    }

    #[test]
    fn a_broken_h265_record_still_says_its_codec() {
        let p = hevc(&[1, 2]);
        assert_eq!(p, PictureInfo { codec: Some("hevc".into()), ..PictureInfo::default() });
    }
}
