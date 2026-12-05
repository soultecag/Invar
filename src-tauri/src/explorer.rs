//! The API Explorer: one request to a vCenter, and the raw response back.
//!
//! It exists for ground rule 1 in `CLAUDE.md`: look at what vCenter actually
//! returns before writing a parser for it. Until now that meant hand-written
//! `curl` with a session token pasted between commands.
//!
//! ## Read-only by construction
//!
//! The webview runs with `withGlobalTauri`, so whatever it can invoke,
//! injected script could invoke too. Nothing here can change a vCenter:
//!
//! - **REST** is GET only, to a path under `/api/` or `/rest/` on the chosen
//!   vCenter. The path is checked character by character, and the built URL's
//!   host is compared with the connection's, so a path cannot send the session
//!   token anywhere else.
//! - **SOAP** is one operation from [`READ_ONLY_OPERATIONS`]: property
//!   retrieval and performance queries. The body is parsed as XML and its one
//!   top-level element checked, rather than its text searched, so a second
//!   operation or a closed-and-reopened `Body` cannot ride along.
//! - **Properties** builds its own `RetrievePropertiesEx` from names that are
//!   validated first.
//!
//! What comes back never includes the session token or cookie: the request is
//! echoed as its path or SOAP body only.

use crate::vcenter::soap::xml_escape;
use crate::vcenter::{SessionCache, VCenterConnection};
use serde::{Deserialize, Serialize};
use std::time::Instant;

/// Read-only SOAP operations the explorer will send. Nothing on this list can
/// change inventory, configuration or a session.
pub const READ_ONLY_OPERATIONS: &[&str] = &[
    "RetrieveServiceContent",
    "RetrievePropertiesEx",
    "ContinueRetrievePropertiesEx",
    "CurrentTime",
    "QueryPerf",
    "QueryPerfCounter",
    "QueryPerfCounterByLevel",
    "QueryAvailablePerfMetric",
    "QueryPerfProviderSummary",
];

/// Responses longer than this are cut, and say so. A `RetrievePropertiesEx`
/// for every property of every VM can run to many megabytes, which a text box
/// in a webview renders badly and nobody reads.
pub const MAX_BODY: usize = 2 * 1024 * 1024;

/// Default and ceiling for how many objects a property read returns.
const DEFAULT_OBJECTS: u32 = 25;
const MAX_OBJECTS: u32 = 500;

/// What the explorer is asked to send.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Request {
    /// `GET <path>` on the REST API.
    Rest { path: String },
    /// Properties of one object type: every object of it (up to
    /// `max_objects`), or the one `moref` names.
    Properties {
        object_type: String,
        #[serde(default)]
        paths: Vec<String>,
        #[serde(default)]
        moref: Option<String>,
        #[serde(default)]
        max_objects: Option<u32>,
    },
    /// One read-only SOAP operation, as XML.
    Soap { body: String },
}

/// What came back, ready to show.
#[derive(Debug, Serialize)]
pub struct Response {
    pub server: String,
    /// What was sent, minus credentials: `GET /api/vcenter/host`, or the SOAP
    /// body.
    pub request: String,
    pub status: u16,
    pub elapsed_ms: u64,
    /// `json`, `xml` or `text`: how the body is formatted.
    pub format: &'static str,
    /// The response, indented when it parsed as JSON or XML.
    pub body: String,
    /// Size of the response as received.
    pub bytes: usize,
    /// Whether `body` was cut at [`MAX_BODY`].
    pub truncated: bool,
}

// ---- validation: pure, so it is tested without a vCenter ----

/// A REST path the explorer will GET, or why not.
pub fn check_rest_path(path: &str) -> Result<String, String> {
    let p = path.trim();
    if !(p.starts_with("/api/") || p.starts_with("/rest/")) {
        return Err("A REST path starts with /api/ or /rest/, for example /api/vcenter/host.".into());
    }
    if p.len() > 2048 {
        return Err("That path is longer than 2048 characters.".into());
    }
    // RFC 3986 path and query characters, minus `#` (a fragment is never
    // sent) and `\`, which some stacks treat as `/`.
    const ALLOWED: &str = "-._~/?&=%:,;+@!$'()*";
    if let Some(bad) = p.chars().find(|c| !(c.is_ascii_alphanumeric() || ALLOWED.contains(*c))) {
        return Err(format!("The path contains {bad:?}, which a REST path cannot. Percent-encode it."));
    }
    let route = p.split('?').next().unwrap_or(p);
    if route.split('/').any(|seg| seg == ".." || seg == ".") || route.contains("//") {
        return Err("The path cannot contain . or .. segments or an empty segment.".into());
    }
    Ok(p.to_string())
}

/// The operation a SOAP body performs, if it is one read-only operation.
pub fn check_soap_body(body: &str) -> Result<String, String> {
    use quick_xml::events::Event;
    use quick_xml::Reader;

    let mut reader = Reader::from_str(body);
    let mut depth = 0usize;
    let mut operation: Option<String> = None;
    let mut closed = false;
    loop {
        let event = reader
            .read_event()
            .map_err(|e| format!("The body is not well-formed XML: {e}"))?;
        match event {
            Event::Start(ref e) | Event::Empty(ref e) => {
                if depth == 0 {
                    if closed {
                        return Err("Send one operation per request.".into());
                    }
                    let raw = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                    let local = raw.rsplit(':').next().unwrap_or(&raw).to_string();
                    if !READ_ONLY_OPERATIONS.contains(&local.as_str()) {
                        return Err(format!(
                            "{local} is not one of the read-only operations the explorer sends: {}.",
                            READ_ONLY_OPERATIONS.join(", ")
                        ));
                    }
                    operation = Some(local);
                }
                if matches!(event, Event::Start(_)) {
                    depth += 1;
                } else if depth == 0 {
                    closed = true;
                }
            }
            Event::End(_) => {
                if depth == 0 {
                    return Err("The body closes an element it never opened.".into());
                }
                depth -= 1;
                if depth == 0 {
                    closed = true;
                }
            }
            Event::Text(ref t) if depth == 0 => {
                if !t.iter().all(u8::is_ascii_whitespace) {
                    return Err("Text outside the operation element is not allowed.".into());
                }
            }
            Event::Decl(_) | Event::PI(_) | Event::DocType(_) => {
                return Err("XML declarations, processing instructions and DOCTYPEs are not allowed. Send the operation element alone.".into());
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if depth != 0 {
        return Err("The body ends before its operation element is closed.".into());
    }
    operation.ok_or_else(|| "The body holds no operation.".into())
}

/// A managed-object type name such as `HostSystem`.
pub fn check_type_name(t: &str) -> Result<String, String> {
    let t = t.trim();
    let ok = !t.is_empty()
        && t.len() <= 64
        && t.starts_with(|c: char| c.is_ascii_uppercase())
        && t.chars().all(|c| c.is_ascii_alphanumeric());
    if ok {
        Ok(t.to_string())
    } else {
        Err(format!("{t:?} is not a managed-object type name, such as HostSystem or VirtualMachine."))
    }
}

/// A property path such as `runtime.connectionState`.
pub fn check_property_path(p: &str) -> Result<String, String> {
    let p = p.trim();
    let segment_ok = |s: &str| {
        s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    if !p.is_empty() && p.len() <= 256 && p.split('.').all(segment_ok) {
        Ok(p.to_string())
    } else {
        Err(format!("{p:?} is not a property path, such as name or runtime.powerState."))
    }
}

/// A managed object reference such as `host-12` or `PerfMgr`.
pub fn check_moref(m: &str) -> Result<String, String> {
    let m = m.trim();
    let ok = !m.is_empty()
        && m.len() <= 128
        && m.starts_with(|c: char| c.is_ascii_alphanumeric())
        && m.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:".contains(c));
    if ok {
        Ok(m.to_string())
    } else {
        Err(format!("{m:?} is not a managed object reference, such as host-12 or vm-1001."))
    }
}

/// Where a property read points.
enum Target<'a> {
    One(&'a str),
    View(&'a str),
}

/// `RetrievePropertiesEx` for `paths` of `object_type`. No paths means every
/// property, which is only offered for a single object.
fn properties_body(object_type: &str, paths: &[String], target: Target<'_>, max_objects: u32) -> String {
    let props = if paths.is_empty() {
        "<vim25:all>true</vim25:all>".to_string()
    } else {
        paths.iter().map(|p| format!("<vim25:pathSet>{}</vim25:pathSet>", xml_escape(p))).collect()
    };
    let object_set = match target {
        Target::One(moref) => format!(
            r#"<vim25:objectSet><vim25:obj type="{}">{}</vim25:obj></vim25:objectSet>"#,
            xml_escape(object_type),
            xml_escape(moref)
        ),
        Target::View(view) => format!(
            r#"<vim25:objectSet><vim25:obj type="ContainerView">{}</vim25:obj><vim25:skip>true</vim25:skip><vim25:selectSet xsi:type="vim25:TraversalSpec"><vim25:name>view</vim25:name><vim25:type>ContainerView</vim25:type><vim25:path>view</vim25:path><vim25:skip>false</vim25:skip></vim25:selectSet></vim25:objectSet>"#,
            xml_escape(view)
        ),
    };
    format!(
        r#"<vim25:RetrievePropertiesEx><vim25:_this type="PropertyCollector">propertyCollector</vim25:_this><vim25:specSet><vim25:propSet><vim25:type>{}</vim25:type>{props}</vim25:propSet>{object_set}</vim25:specSet><vim25:options><vim25:maxObjects>{max_objects}</vim25:maxObjects></vim25:options></vim25:RetrievePropertiesEx>"#,
        xml_escape(object_type)
    )
}

/// XML re-indented for reading. Falls back to the text as received if it
/// does not parse, since a malformed response is worth seeing too.
pub fn indent_xml(text: &str) -> String {
    use quick_xml::events::Event;
    use quick_xml::{Reader, Writer};

    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);
    let mut writer = Writer::new_with_indent(Vec::new(), b' ', 2);
    loop {
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(event) => {
                if writer.write_event(event).is_err() {
                    return text.to_string();
                }
            }
            Err(_) => return text.to_string(),
        }
    }
    String::from_utf8(writer.into_inner()).unwrap_or_else(|_| text.to_string())
}

/// Cut `body` to [`MAX_BODY`] on a character boundary.
fn limit(mut body: String) -> (String, bool) {
    if body.len() <= MAX_BODY {
        return (body, false);
    }
    let mut cut = MAX_BODY;
    while !body.is_char_boundary(cut) {
        cut -= 1;
    }
    body.truncate(cut);
    (body, true)
}

fn finish(
    server: String,
    request: String,
    status: u16,
    started: Instant,
    raw: String,
    format: &'static str,
) -> Response {
    let bytes = raw.len();
    let pretty = match format {
        "xml" => indent_xml(&raw),
        "json" => serde_json::from_str::<serde_json::Value>(&raw)
            .ok()
            .and_then(|v| serde_json::to_string_pretty(&v).ok())
            .unwrap_or(raw),
        _ => raw,
    };
    let (body, truncated) = limit(pretty);
    Response {
        server,
        request,
        status,
        elapsed_ms: started.elapsed().as_millis() as u64,
        format,
        body,
        bytes,
        truncated,
    }
}

// ---- I/O ----

/// Send one explorer request to `conn`.
pub async fn run(conn: &VCenterConnection, cache: &SessionCache, request: Request) -> Result<Response, String> {
    let server = conn.label();
    // Validate before logging in, so a typo costs nothing.
    match request {
        Request::Rest { path } => {
            let path = check_rest_path(&path)?;
            let session = cache.get(conn).await?;
            let url = reqwest::Url::parse(&format!("{}{path}", session.rest.base()))
                .map_err(|e| format!("could not build a URL from {path}: {e}"))?;
            let expected = reqwest::Url::parse(session.rest.base()).ok();
            if url.host_str() != expected.as_ref().and_then(|u| u.host_str()) {
                return Err("That path would leave the vCenter it was sent to.".into());
            }
            let started = Instant::now();
            let (status, content_type, text) = session.rest.get_raw(&path).await?;
            let format = match content_type.as_deref() {
                Some(t) if t.contains("json") => "json",
                Some(t) if t.contains("xml") => "xml",
                _ if text.trim_start().starts_with(['{', '[']) => "json",
                _ => "text",
            };
            Ok(finish(server, format!("GET {path}"), status.as_u16(), started, text, format))
        }
        Request::Soap { body } => {
            check_soap_body(&body)?;
            let session = cache.get(conn).await?;
            let started = Instant::now();
            let (status, text) = session.soap.call_raw(body.trim()).await?;
            Ok(finish(server, body.trim().to_string(), status.as_u16(), started, text, "xml"))
        }
        Request::Properties { object_type, paths, moref, max_objects } => {
            let object_type = check_type_name(&object_type)?;
            let paths = paths
                .iter()
                .filter(|p| !p.trim().is_empty())
                .map(|p| check_property_path(p))
                .collect::<Result<Vec<_>, _>>()?;
            let moref = moref.filter(|m| !m.trim().is_empty()).map(|m| check_moref(&m)).transpose()?;
            if paths.is_empty() && moref.is_none() {
                return Err("Name at least one property, or give a moref to read every property of that one object.".into());
            }
            let max = max_objects.unwrap_or(DEFAULT_OBJECTS).clamp(1, MAX_OBJECTS);
            let session = cache.get(conn).await?;
            let started = Instant::now();
            match moref {
                Some(m) => {
                    let body = properties_body(&object_type, &paths, Target::One(&m), max);
                    let (status, text) = session.soap.call_raw(&body).await?;
                    Ok(finish(server, body, status.as_u16(), started, text, "xml"))
                }
                None => {
                    let view = session.soap.create_container_view(&[object_type.as_str()]).await?;
                    let body = properties_body(&object_type, &paths, Target::View(&view), max);
                    let result = session.soap.call_raw(&body).await;
                    // The view lives on the session until logout otherwise.
                    if let Err(e) = session.soap.destroy_view(&view).await {
                        eprintln!("warning: could not destroy the explorer's container view: {e}");
                    }
                    let (status, text) = result?;
                    Ok(finish(server, body, status.as_u16(), started, text, "xml"))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rest_paths_stay_under_the_api() {
        assert_eq!(check_rest_path(" /api/vcenter/host ").unwrap(), "/api/vcenter/host");
        assert!(check_rest_path("/rest/vcenter/vm?filter.power_states=POWERED_ON").is_ok());
        assert!(check_rest_path("/api/vcenter/vm/vm-1001/hardware").is_ok());
        for bad in [
            "api/vcenter/host",
            "/sdk",
            "/ui/",
            "https://evil.example/api/x",
            "/api/../ui",
            "/api/./x",
            "/api//x",
            "/api/x y",
            "/api/x#frag",
            "/api/x\\y",
            "/api/<script>",
        ] {
            assert!(check_rest_path(bad).is_err(), "{bad} should be refused");
        }
    }

    #[test]
    fn read_only_operations_pass() {
        assert_eq!(
            check_soap_body(r#"<vim25:RetrieveServiceContent><vim25:_this type="ServiceInstance">ServiceInstance</vim25:_this></vim25:RetrieveServiceContent>"#).unwrap(),
            "RetrieveServiceContent"
        );
        assert_eq!(
            check_soap_body("  <QueryPerf xmlns=\"urn:vim25\"><_this type=\"PerformanceManager\">PerfMgr</_this></QueryPerf>\n").unwrap(),
            "QueryPerf"
        );
        assert_eq!(check_soap_body("<vim25:CurrentTime/>").unwrap(), "CurrentTime");
    }

    #[test]
    fn anything_that_could_write_is_refused() {
        for op in ["Login", "Logout", "PowerOffVM_Task", "Destroy_Task", "CreateSnapshot_Task", "TerminateSession", "UpdatePerfInterval", "CreateContainerView", "DestroyView"] {
            let body = format!("<vim25:{op}><vim25:_this type=\"X\">x</vim25:_this></vim25:{op}>");
            assert!(check_soap_body(&body).is_err(), "{op} should be refused");
        }
    }

    #[test]
    fn a_second_operation_cannot_ride_along() {
        let cases = [
            "<vim25:CurrentTime/><vim25:PowerOffVM_Task/>",
            "<vim25:CurrentTime></vim25:CurrentTime><vim25:Destroy_Task/>",
            "<vim25:CurrentTime/></soapenv:Body><soapenv:Body><vim25:Destroy_Task/>",
            "<vim25:CurrentTime/> trailing text",
            r#"<?xml version="1.0"?><vim25:CurrentTime/>"#,
            r#"<!DOCTYPE x [<!ENTITY a "b">]><vim25:CurrentTime/>"#,
            "<vim25:RetrievePropertiesEx>",
            "",
        ];
        for body in cases {
            assert!(check_soap_body(body).is_err(), "{body:?} should be refused");
        }
    }

    #[test]
    fn names_are_checked_before_they_reach_xml() {
        assert!(check_type_name("HostSystem").is_ok());
        assert!(check_type_name("hostSystem").is_err());
        assert!(check_type_name("Host<System").is_err());
        assert!(check_property_path("runtime.connectionState").is_ok());
        assert!(check_property_path("config.hardware.device").is_ok());
        assert!(check_property_path("runtime..x").is_err());
        assert!(check_property_path("name</vim25:pathSet>").is_err());
        assert!(check_moref("host-12").is_ok());
        assert!(check_moref("PerfMgr").is_ok());
        assert!(check_moref("vm-1\"><x").is_err());
    }

    #[test]
    fn a_property_read_is_itself_a_read_only_operation() {
        let one = properties_body("HostSystem", &["name".into()], Target::One("host-12"), 25);
        assert_eq!(check_soap_body(&one).unwrap(), "RetrievePropertiesEx");
        assert!(one.contains(r#"<vim25:obj type="HostSystem">host-12</vim25:obj>"#));
        let all = properties_body("HostSystem", &[], Target::One("host-12"), 25);
        assert!(all.contains("<vim25:all>true</vim25:all>"));
        let view = properties_body("VirtualMachine", &["name".into()], Target::View("session[1]view"), 10);
        assert!(view.contains("<vim25:maxObjects>10</vim25:maxObjects>"));
        assert!(view.contains("ContainerView"));
    }

    #[test]
    fn xml_is_indented_and_bad_xml_is_shown_as_received() {
        let pretty = indent_xml("<a><b>1</b><c/></a>");
        assert!(pretty.contains("\n  <b>1</b>"), "{pretty}");
        assert_eq!(indent_xml("<a><b></a>"), "<a><b></a>");
    }

    #[test]
    fn long_bodies_are_cut_on_a_character_boundary() {
        let body = "é".repeat(MAX_BODY);
        let (cut, truncated) = limit(body);
        assert!(truncated);
        assert!(cut.len() <= MAX_BODY);
        assert!(cut.chars().all(|c| c == 'é'));
    }
}
