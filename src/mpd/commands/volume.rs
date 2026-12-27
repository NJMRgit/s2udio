use derive_more::AsRef;
use serde::Serialize;

use crate::mpd::{FromMpd, LineHandled, errors::MpdError};

#[derive(Debug, Serialize, PartialEq, AsRef, Clone, Copy)]
pub struct Volume(u32);

impl Default for Volume {
    fn default() -> Self {
        // An output with no mixer (MPD omits the `volume` status key, or
        // reports `volume: -1`) plays at full scale. A default of 0 made
        // every mpv launch start silent and every empty volume reply reset
        // the video volume to 0.
        Self(100)
    }
}

impl Bound<u32> for Volume {
    fn value(&self) -> &u32 {
        &self.0
    }

    fn set_value(&mut self, value: u32) -> &Self {
        self.0 = value.clamp(0, 100);
        self
    }

    fn inc(&mut self) -> &Self {
        if self.0 < 100 {
            self.0 += 1;
        }
        self
    }

    fn inc_by(&mut self, step: u32) -> &Self {
        self.0 = self.0.saturating_add(step).min(100);
        self
    }

    fn dec(&mut self) -> &Self {
        if self.0 > 0 {
            self.0 -= 1;
        }
        self
    }

    fn dec_by(&mut self, step: u32) -> &Self {
        self.0 = self.0.saturating_sub(step);
        self
    }
}

impl Volume {
    pub fn new(value: u32) -> Self {
        Self(value.clamp(0, 100))
    }
}

#[allow(dead_code)]
pub trait Bound<T> {
    fn value(&self) -> &T;
    fn set_value(&mut self, value: T) -> &Self;
    fn inc(&mut self) -> &Self;
    fn inc_by(&mut self, step: T) -> &Self;
    fn dec(&mut self) -> &Self;
    fn dec_by(&mut self, step: T) -> &Self;
}

/// The reply to MPD's `getvol`. `None` means the output has no mixer: MPD
/// answers `getvol` with just `OK` (newer versions) or `volume: -1` (older
/// versions). This is kept distinct from a real `0` volume so a mixer event
/// without a mixer cannot reset the video volume to zero or full scale.
#[derive(Debug, Default)]
pub(crate) struct MixerVolume(pub Option<Volume>);

impl FromMpd for Volume {
    fn next_internal(&mut self, key: &str, value: String) -> Result<LineHandled, MpdError> {
        if key == "volume" {
            // -1 = no mixer (see `commands::status`): full volume plays
            // out, so report 100 instead of failing the parse / showing 0.
            self.0 = if value == "-1" { 100 } else { value.parse()? };
            Ok(LineHandled::Yes)
        } else {
            Ok(LineHandled::No { value })
        }
    }
}

impl FromMpd for MixerVolume {
    fn next_internal(&mut self, key: &str, value: String) -> Result<LineHandled, MpdError> {
        if key == "volume" {
            self.0 = if value == "-1" {
                None
            } else {
                Some(Volume::new(value.parse()?))
            };
            Ok(LineHandled::Yes)
        } else {
            Ok(LineHandled::No { value })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Bound as _, MixerVolume, Volume};
    use crate::mpd::FromMpd;

    #[test]
    fn no_mixer_volume_parses_as_full() {
        let mut volume = Volume::default();
        volume.next_internal("volume", "-1".to_owned()).unwrap();
        assert_eq!(*volume.value(), 100);

        volume.next_internal("volume", "65".to_owned()).unwrap();
        assert_eq!(*volume.value(), 65);
    }

    #[test]
    fn default_volume_is_full_scale() {
        assert_eq!(*Volume::default().value(), 100);
    }

    /// `getvol` on a no-mixer output comes back with no `volume` line (MPD
    /// 0.25) or `volume: -1` (older MPDs). Both must read as "no mixer"
    /// rather than as a 0% volume, so a Mixer idle event cannot push 0 to mpv.
    #[test]
    fn getvol_without_a_mixer_is_none() {
        let empty = MixerVolume::default();
        assert!(empty.0.is_none(), "an empty getvol reply means no mixer");

        let mut minus_one = MixerVolume::default();
        minus_one.next_internal("volume", "-1".to_owned()).unwrap();
        assert!(minus_one.0.is_none(), "volume: -1 means no mixer");

        let mut real = MixerVolume::default();
        real.next_internal("volume", "42".to_owned()).unwrap();
        assert_eq!(real.0.map(|v| *v.value()), Some(42));

        let mut zero = MixerVolume::default();
        zero.next_internal("volume", "0".to_owned()).unwrap();
        assert_eq!(zero.0.map(|v| *v.value()), Some(0), "a real zero stays zero");
    }
}
