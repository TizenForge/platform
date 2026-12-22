use crate::{Check, Outcome, Skip, message};
use tizenforge_app::ErrorKind;
use tizenforge_system::{AudioCoding, AudioDescriptor, Edid, EdidOverride, HdmiAudio, HdmiSwitch};

// The override reloads the EDID twice, and the picture of an HDMI input goes black each time.
pub(crate) const CHECKS: &[Check] =
    &[("HDMI", "EDID", |_| edid()), ("HDMI", "sound path", |_| sound_path()), ("HDMI", "EDID override", |_| edid_override())];

const PORTS: u8 = 4;

fn edid() -> Outcome {
    let mut lines = Vec::new();
    for port in 1..=PORTS {
        let edid = read(port)?;
        let address = edid.physical_address().ok_or(message(format!("port {port}: no HDMI vendor block")))?;
        if address != [port << 4, 0] {
            return Err(message(format!("port {port} has the physical address {address:02x?}")));
        }
        if edid.audio().is_empty() {
            return Err(message(format!("port {port} gives no audio format")));
        }
        lines.push(format!("{port}: {}", names(&edid.audio())));
    }
    Ok(lines.join("; "))
}

fn sound_path() -> Outcome {
    let earc = skip_without_root(HdmiAudio::earc_active())?;
    let source = HdmiAudio::main_source()?;
    if HdmiAudio::input_plays()? != source.starts_with("HDMI") {
        return Err(message(format!("input_plays does not fit the source {source:?}")));
    }
    Ok(format!("eARC {earc}, main source {source:?}, HDMI input coding {:?}", HdmiAudio::input_coding()?))
}

fn edid_override() -> Outcome {
    skip_without_root(HdmiSwitch::edid(1))?;
    if EdidOverride::remove_stale()? {
        log::warn!("checks: an earlier EDID override was in place");
    }
    let stock: Vec<Edid> = (1..=PORTS).map(read).collect::<Result<_, _>>()?;
    if stock.iter().any(|edid| edid.audio().iter().any(|format| format.coding() == AudioCoding::Dts)) {
        return Err(Box::new(Skip("the stock EDID already gives DTS".into())));
    }
    let edid_override = EdidOverride::install(&AudioDescriptor::ALL_DTS)?;
    let installed = EdidOverride::installed()?;
    let changed: Vec<Edid> = (1..=PORTS).map(read).collect::<Result<_, _>>()?;
    edid_override.remove()?;
    let restored: Vec<Edid> = (1..=PORTS).map(read).collect::<Result<_, _>>()?;
    if !installed {
        return Err(message("the mount table does not show the override"));
    }
    for (port, edid) in (1..=PORTS).zip(&changed) {
        if !AudioDescriptor::ALL_DTS.iter().all(|format| edid.audio().contains(format)) {
            return Err(message(format!("port {port} gives {} with the override", names(&edid.audio()))));
        }
    }
    if restored != stock {
        return Err(message("the EDID after the removal differs from the EDID before the override"));
    }
    if EdidOverride::installed()? {
        return Err(message("the override stays after the removal"));
    }
    Ok(format!("port 1 with the override: {}", names(&changed[0].audio())))
}

fn read(port: u8) -> Result<Edid, crate::Error> {
    skip_without_root(HdmiSwitch::edid(port))
}

fn skip_without_root<T>(result: tizenforge_app::Result<T>) -> Result<T, crate::Error> {
    match result {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => Err(Box::new(Skip(format!("needs root: {error}")))),
        other => Ok(other?),
    }
}

fn names(formats: &[AudioDescriptor]) -> String {
    formats.iter().map(|format| format.to_string()).collect::<Vec<_>>().join(", ")
}
