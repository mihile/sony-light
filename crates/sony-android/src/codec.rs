//! Passive Android audio endpoint report.
pub(crate) struct Standby {
    pub state: sony_mdr_core::DeviceState,
}

impl Standby {
    pub fn parse(report: &str) -> Option<Self> {
        let mut fields = report.split('|');
        let model = fields.next()?;
        let address = fields.next()?;
        let codec = fields.next()?;
        if model.is_empty() || address.is_empty() || fields.next().is_some() {
            return None;
        }
        Some(Self {
            state: sony_mdr_core::DeviceState {
                connected: true,
                audio_only: true,
                model_name: model.into(),
                audio_codec: codec.into(),
                ..Default::default()
            },
        })
    }
}

#[test]
fn reads_only_reported_codec() {
    for codec in ["AAC", "LDAC", "SBC", "LC3 (LE Audio)", ""] {
        let audio = Standby::parse(&format!("WF-1000XM4|A|{codec}")).unwrap();
        assert_eq!(audio.state.audio_codec, codec);
        assert!(audio.state.audio_only);
    }
    assert!(Standby::parse("WF-1000XM4||AAC").is_none());
}
