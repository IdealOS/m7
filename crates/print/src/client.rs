//! Talking to a printer: IPP (RFC 8011) over HTTP. Only `ipp://` for now: printers
//! sign their own certificates, so `ipps://` needs a way to trust them first (#872).

use std::io::{Cursor, Read};
use std::time::Duration;

use ipp::attribute::IppAttribute;
use ipp::model::DelimiterTag;
use ipp::operation::{GetPrinterAttributes, IppOperation, PrintJob};
use ipp::parser::IppParser;
use ipp::request::IppRequestResponse;
use ipp::value::IppValue;

use crate::plan::Plan;
use crate::printer::{ATTRIBUTES, PWG_RASTER, Printer};

/// The port IPP uses unless an address says another.
const PORT: u16 = 631;
const CONNECT_TIME: Duration = Duration::from_secs(10);
/// How long a printer gets to say what it is.
const ASK_TIME: Duration = Duration::from_secs(30);
/// How long a printer gets to answer once it has a whole job.
const ANSWER_TIME: Duration = Duration::from_secs(5 * 60);
/// The longest answer read.
const MAX_ANSWER: u64 = 4 * 1024 * 1024;

/// A printer at an address.
pub struct Client {
    agent: ureq::Agent,
    /// As IPP names it, and as HTTP does.
    uri: ipp::prelude::Uri,
    url: String,
}

/// A job the printer accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accepted {
    pub job: Option<i32>,
    /// Attributes it took the job without (it has its own way of doing those).
    pub ignored: Vec<String>,
}

impl Client {
    /// The printer at `uri`: `ipp://HOST[:PORT]/PATH`.
    pub fn new(uri: &str) -> Result<Client, String> {
        let bad = || format!("a printer's address is ipp://HOST/ipp/print, not {uri}");
        let parsed: ipp::prelude::Uri = uri.parse().map_err(|_| bad())?;
        match parsed.scheme_str() {
            Some("ipp") => {}
            Some("ipps") => return Err("printing over ipps:// isn't supported yet; try ipp://".into()),
            _ => return Err(bad()),
        }
        let authority = parsed.authority().ok_or_else(bad)?;
        if authority.as_str().contains('@') || authority.host().is_empty() {
            return Err(bad());
        }
        let url =
            format!("http://{}:{}{}", authority.host(), parsed.port_u16().unwrap_or(PORT), parsed.path());
        // `.local` names, as printers have, are only found over mDNS on the device.
        let agent = mdns::agent(
            ureq::Agent::config_builder()
                .timeout_connect(Some(CONNECT_TIME))
                .timeout_recv_response(Some(ANSWER_TIME))
                .http_status_as_error(false)
                .max_redirects(0)
                .user_agent("idealos-print")
                .build(),
        );
        Ok(Client { agent, uri: parsed, url })
    }

    /// What the printer takes.
    pub fn printer(&self) -> Result<Printer, String> {
        let ask = GetPrinterAttributes::with_attributes(self.uri.clone(), ATTRIBUTES).map_err(said)?;
        let answer = self.send(ask.into_ipp_request(), Some(ASK_TIME))?;
        Ok(Printer::read(answer.attributes()))
    }

    /// Print what `job` reads, PWG raster drawn as `plan` says, named `name`.
    pub fn print(
        &self,
        plan: &Plan,
        printer: &Printer,
        name: &str,
        job: impl Read + Send + 'static,
    ) -> Result<Accepted, String> {
        let payload = ipp::payload::IppPayload::new(job);
        let name = short_name(name);
        let mut ask = PrintJob::new(self.uri.clone(), payload, Some("idealos"), Some(name), Some(PWG_RASTER))
            .map_err(said)?;
        let keyword = |k: &str| IppValue::new_keyword(k).map_err(said);
        let dpi = i32::try_from(plan.dpi).map_err(said)?;
        let settings = [
            ("media", keyword(&plan.media.name)?),
            ("sides", keyword(plan.sides.keyword())?),
            ("print-color-mode", keyword(if plan.gray { "monochrome" } else { "color" })?),
            ("printer-resolution", IppValue::new_resolution(dpi, dpi, 3)),
        ];
        for (name, value) in settings {
            // A printer may refuse a job over an attribute it doesn't know, or a
            // resolution it only takes in the raster itself (which says it anyway).
            let known = printer.job_attributes.iter().any(|a| a == name);
            if known && (name != "printer-resolution" || printer.job_dpi.contains(&plan.dpi)) {
                ask.add_attribute(IppAttribute::with_name(name, value).map_err(said)?);
            }
        }
        let answer = self.send(ask.into_ipp_request(), None)?;
        let group = |tag| answer.attributes().first_of(tag);
        let job = group(DelimiterTag::JobAttributes).and_then(|g| match g.get("job-id")?.value() {
            IppValue::Integer(id) => Some(*id),
            _ => None,
        });
        Ok(Accepted { job, ignored: unsupported(&answer) })
    }

    fn send(&self, ask: IppRequestResponse, limit: Option<Duration>) -> Result<IppRequestResponse, String> {
        let answer = self
            .agent
            .post(&self.url)
            .config()
            .timeout_global(limit)
            .build()
            .header("Content-Type", "application/ipp")
            .send(ureq::SendBody::from_owned_reader(ask.into_read()))
            .map_err(|e| format!("{}: {e}", self.url))?;
        let status = answer.status().as_u16();
        if status == 426 {
            return Err("the printer only takes encrypted connections, which aren't supported yet".into());
        }
        if status != 200 {
            return Err(format!("{} answered HTTP {status}", self.url));
        }
        let bytes = answer.into_body().into_with_config().limit(MAX_ANSWER).read_to_vec().map_err(said)?;
        let answer =
            IppParser::new(Cursor::new(bytes)).parse().map_err(|e| format!("the printer's answer: {e}"))?;
        let status = answer.header().status_code();
        if status.is_success() {
            return Ok(answer);
        }
        let unsupported = unsupported(&answer);
        let over =
            if unsupported.is_empty() { String::new() } else { format!(" ({})", unsupported.join(", ")) };
        Err(format!("the printer refused: {status}{over}"))
    }
}

/// The attributes a printer didn't take.
fn unsupported(answer: &IppRequestResponse) -> Vec<String> {
    let group = answer.attributes().first_of(DelimiterTag::UnsupportedAttributes);
    group.map(|g| g.attributes().iter().map(|a| a.name().as_str().to_owned()).collect()).unwrap_or_default()
}

fn said(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// A job's name, cut to the 255 bytes IPP allows between characters.
fn short_name(name: &str) -> &str {
    let mut end = name.len().min(255);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    &name[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_ipp_at_port_631_unless_it_says() {
        let url = |u: &str| Client::new(u).map(|c| c.url);
        assert_eq!(url("ipp://laser.local/ipp/print").unwrap(), "http://laser.local:631/ipp/print");
        assert_eq!(url("ipp://127.0.0.1:8631/ipp/print").unwrap(), "http://127.0.0.1:8631/ipp/print");
        for bad in ["ipps://laser.local/ipp/print", "http://laser.local/", "laser.local", "", "ipp://a:b@c/"]
        {
            assert!(url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_long_name_is_cut_between_characters() {
        let long = "é".repeat(200);
        assert_eq!(short_name(&long).len(), 254);
        assert_eq!(short_name("Garden Notes"), "Garden Notes");
    }
}
