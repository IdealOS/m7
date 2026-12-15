//! Talking to a printer: IPP (RFC 8011) over HTTP. Only `ipp://` for now: printers
//! sign their own certificates, so `ipps://` needs a way to trust them first (#872).

use std::io::{Cursor, Read};
use std::time::Duration;

use ipp::attribute::IppAttribute;
use ipp::model::{DelimiterTag, StatusCode};
use ipp::operation::{
    CancelJob, CreateJob, GetJobAttributes, GetPrinterAttributes, IppOperation, PrintJob, SendDocument,
};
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
/// How long a printer gets to say how it, or a job, is doing.
const LOOK_TIME: Duration = Duration::from_secs(5);
/// How long a printer gets to answer once it has a whole job.
const ANSWER_TIME: Duration = Duration::from_secs(5 * 60);
/// The longest answer read.
const MAX_ANSWER: u64 = 4 * 1024 * 1024;

/// Who jobs are from, as printers are told.
const USER: &str = "idealos";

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

    /// What the printer takes, and how it is.
    pub fn printer(&self) -> Result<Printer, Failure> {
        self.ask_printer(ATTRIBUTES, ASK_TIME)
    }

    /// Only how the printer is: whether it has stopped, and its reasons.
    pub fn health(&self) -> Result<Printer, Failure> {
        self.ask_printer(&["printer-state", "printer-state-reasons"], LOOK_TIME)
    }

    fn ask_printer(&self, attributes: &[&str], limit: Duration) -> Result<Printer, Failure> {
        let ask = GetPrinterAttributes::with_attributes(self.uri.clone(), attributes).map_err(odd)?;
        let answer = self.send(ask.into_ipp_request(), Some(limit))?;
        Ok(Printer::read(answer.attributes()))
    }

    /// Print what `job` reads, PWG raster drawn as `plan` says, named `name`: in one
    /// request, which every printer takes. Its number isn't known until it's all sent.
    pub fn print(
        &self,
        plan: &Plan,
        printer: &Printer,
        name: &str,
        job: impl Read + Send + 'static,
    ) -> Result<Accepted, Failure> {
        let payload = ipp::payload::IppPayload::new(job);
        let name = short_name(name);
        let mut ask = PrintJob::new(self.uri.clone(), payload, Some(USER), Some(name), Some(PWG_RASTER))
            .map_err(odd)?;
        for attribute in settings(plan, printer)? {
            ask.add_attribute(attribute);
        }
        Ok(accepted(&self.send(ask.into_ipp_request(), None)?))
    }

    /// Make a job to be sent with [`Client::send_document`], for a printer that
    /// [makes them](Printer::makes_jobs).
    pub fn create(&self, plan: &Plan, printer: &Printer, name: &str) -> Result<Accepted, Failure> {
        let mut ask = CreateJob::new(self.uri.clone(), Some(short_name(name))).map_err(odd)?;
        for attribute in settings(plan, printer)? {
            ask.add_attribute(attribute);
        }
        let mut ask = ask.into_ipp_request();
        // The crate leaves out who's asking, and a printer may let only them cancel it.
        let user = IppValue::new_name_without_language(USER).map_err(odd)?;
        let user = IppAttribute::with_name("requesting-user-name", user).map_err(odd)?;
        ask.attributes_mut().add(DelimiterTag::OperationAttributes, user);
        Ok(accepted(&self.send(ask, Some(ASK_TIME))?))
    }

    /// Send what `document` reads as all of job `job`.
    pub fn send_document(&self, job: i32, document: impl Read + Send + 'static) -> Result<(), Failure> {
        let payload = ipp::payload::IppPayload::new(document);
        let ask = SendDocument::new(self.uri.clone(), job, payload, Some(USER), Some(PWG_RASTER), true)
            .map_err(odd)?;
        self.send(ask.into_ipp_request(), None).map(|_| ())
    }

    /// How job `job` is doing.
    pub fn job(&self, job: i32) -> Result<Progress, Failure> {
        let ask = GetJobAttributes::new(self.uri.clone(), job, Some(USER)).map_err(odd)?;
        let answer = match self.send(ask.into_ipp_request(), Some(LOOK_TIME)) {
            // Printers forget jobs they've finished, some at once.
            Err(Failure::Refused { forgotten: true, .. }) => return Ok(Progress::Done),
            answer => answer?,
        };
        let group = answer.attributes().first_of(DelimiterTag::JobAttributes);
        let state = group.and_then(|g| g.get("job-state")).map(|a| a.value());
        Ok(match state {
            Some(IppValue::Enum(7)) => Progress::Cancelled,
            Some(IppValue::Enum(8)) => Progress::Aborted,
            Some(IppValue::Enum(9)) => Progress::Done,
            Some(_) => Progress::Going,
            // It doesn't say, and never will: having taken the job is all there is to know.
            None => Progress::Done,
        })
    }

    /// Cancel job `job`.
    pub fn cancel(&self, job: i32) -> Result<(), Failure> {
        let ask = CancelJob::new(self.uri.clone(), job, Some(USER)).map_err(odd)?;
        self.send(ask.into_ipp_request(), Some(LOOK_TIME)).map(|_| ())
    }

    fn send(&self, ask: IppRequestResponse, limit: Option<Duration>) -> Result<IppRequestResponse, Failure> {
        let answer = self
            .agent
            .post(&self.url)
            .config()
            .timeout_global(limit)
            .build()
            .header("Content-Type", "application/ipp")
            .send(ureq::SendBody::from_owned_reader(ask.into_read()))
            .map_err(|e| Failure::Unreachable(format!("{}: {e}", self.url)))?;
        let status = answer.status().as_u16();
        if status == 426 {
            return Err(odd("the printer only takes encrypted connections, which aren't supported yet"));
        }
        if status != 200 {
            return Err(odd(format!("{} answered HTTP {status}", self.url)));
        }
        let bytes = answer
            .into_body()
            .into_with_config()
            .limit(MAX_ANSWER)
            .read_to_vec()
            .map_err(|e| Failure::Unreachable(e.to_string()))?;
        let answer = IppParser::new(Cursor::new(bytes))
            .parse()
            .map_err(|e| odd(format!("the printer's answer: {e}")))?;
        let status = answer.header().status_code();
        if status.is_success() {
            return Ok(answer);
        }
        let unsupported = unsupported(&answer);
        let over =
            if unsupported.is_empty() { String::new() } else { format!(" ({})", unsupported.join(", ")) };
        Err(Failure::Refused {
            forgotten: matches!(status, StatusCode::ClientErrorNotFound | StatusCode::ClientErrorGone),
            why: format!("the printer refused: {status}{over}"),
        })
    }
}

/// How a job that's been sent is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// Waiting or printing.
    Going,
    Done,
    /// At the printer, or by us.
    Cancelled,
    /// The printer gave up on it.
    Aborted,
}

/// Why something asked of a printer didn't happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// It didn't answer, or stopped partway.
    Unreachable(String),
    /// It answered no. `forgotten` if what was asked about isn't there any more.
    Refused { forgotten: bool, why: String },
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Failure::Unreachable(why) | Failure::Refused { why, .. } => f.write_str(why),
        }
    }
}

impl From<Failure> for String {
    fn from(f: Failure) -> String {
        f.to_string()
    }
}

/// A request or an answer that makes no sense.
fn odd(e: impl std::fmt::Display) -> Failure {
    Failure::Refused { forgotten: false, why: e.to_string() }
}

/// What a job for `plan` asks of `printer`, as far as it knows how.
fn settings(plan: &Plan, printer: &Printer) -> Result<Vec<IppAttribute>, Failure> {
    let keyword = |k: &str| IppValue::new_keyword(k).map_err(odd);
    let dpi = i32::try_from(plan.dpi).map_err(odd)?;
    let mut settings = vec![
        ("media", keyword(&plan.media.name)?),
        ("sides", keyword(plan.sides.keyword())?),
        ("print-color-mode", keyword(if plan.gray { "monochrome" } else { "color" })?),
        ("printer-resolution", IppValue::new_resolution(dpi, dpi, 3)),
    ];
    if plan.copies > 1 {
        settings.push(("copies", IppValue::Integer(i32::try_from(plan.copies).map_err(odd)?)));
    }
    // A printer may refuse a job over an attribute it doesn't know, or a resolution it
    // only takes in the raster itself (which says it anyway).
    settings.retain(|(name, _)| {
        let known = printer.job_attributes.iter().any(|a| a == name);
        known && (*name != "printer-resolution" || printer.job_dpi.contains(&plan.dpi))
    });
    settings.into_iter().map(|(name, value)| IppAttribute::with_name(name, value).map_err(odd)).collect()
}

fn accepted(answer: &IppRequestResponse) -> Accepted {
    let group = answer.attributes().first_of(DelimiterTag::JobAttributes);
    let job = group.and_then(|g| match g.get("job-id")?.value() {
        IppValue::Integer(id) => Some(*id),
        _ => None,
    });
    Accepted { job, ignored: unsupported(answer) }
}

/// The attributes a printer didn't take.
fn unsupported(answer: &IppRequestResponse) -> Vec<String> {
    let group = answer.attributes().first_of(DelimiterTag::UnsupportedAttributes);
    group.map(|g| g.attributes().iter().map(|a| a.name().as_str().to_owned()).collect()).unwrap_or_default()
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
