//! `osctl printers`: the AirPrint and IPP Everywhere printers on the network, and
//! what each says it can do. Needs no bus: it asks the network itself.

use std::io::Write;
use std::time::Duration;

use print::find::{Advert, find};

const WAIT: Duration = Duration::from_millis(1500);

pub fn run(out: &mut impl Write) -> Result<(), String> {
    let printers = find(WAIT).map_err(|e| format!("looking on the network: {e}"))?;
    if printers.is_empty() {
        return writeln!(out, "no printers answered").map_err(|e| e.to_string());
    }
    for p in &printers {
        writeln!(out, "{}", line(p)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// "Laser  ipp://laser.local/ipp/print  grey, two-sided  (pwg-raster, urf)".
fn line(p: &Advert) -> String {
    let mut can = Vec::new();
    can.extend(p.color.map(|c| if c { "colour" } else { "grey" }));
    can.extend(p.duplex.map(|d| if d { "two-sided" } else { "one-sided" }));
    let mut line = format!("{}  {}", p.name, p.uri);
    if let Some(place) = &p.place {
        line += &format!("  {place}");
    }
    if !can.is_empty() {
        line += &format!("  {}", can.join(", "));
    }
    let formats: Vec<&str> = p
        .formats
        .iter()
        .filter(|f| *f != "application/octet-stream") // "guess": says nothing
        .map(|f| f.rsplit('/').next().unwrap_or(f))
        .collect();
    if !formats.is_empty() {
        line += &format!("  ({})", formats.join(", "));
    }
    if !p.usable() {
        line += "  can't be printed to from here";
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_says_what_a_printer_can_do() {
        let mut p = Advert {
            name: "Laser".into(),
            uri: "ipp://laser.local/ipp/print".into(),
            uuid: None,
            model: None,
            place: None,
            formats: ["application/octet-stream", "image/pwg-raster"].map(String::from).into(),
            color: Some(false),
            duplex: Some(true),
        };
        assert_eq!(line(&p), "Laser  ipp://laser.local/ipp/print  grey, two-sided  (pwg-raster)");
        p.place = Some("Upstairs".into());
        p.formats = vec!["application/pdf".into()];
        (p.color, p.duplex) = (None, None);
        assert_eq!(
            line(&p),
            "Laser  ipp://laser.local/ipp/print  Upstairs  (pdf)  can't be printed to from here"
        );
    }
}
