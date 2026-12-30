//! Only the opt-in Client jar is used. No browser or OS cookie stores are read.
use crate::{now_ms, records};
use cookie::Cookie;
use mercury_core::Context;
use reqwest::{
    Url,
    header::{COOKIE, HeaderMap, HeaderValue},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashSet, net::IpAddr, sync::Mutex};

static LOCK: Mutex<()> = Mutex::new(());
const FILE: &str = "request_cookies.json";
const MAX_JAR: usize = 3000;

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct Record {
    domain: String,
    host_only: bool,
    path: String,
    name: String,
    value: String,
    #[serde(default)]
    expires: i64,
    secure: bool,
    http_only: bool,
}

fn host(url: &Url) -> &str {
    url.host_str().unwrap_or_default().trim_matches(['[', ']'])
}

fn subdomain(name: &str, domain: &str) -> bool {
    name.parse::<IpAddr>().is_err()
        && name.strip_suffix(domain).is_some_and(|s| s.ends_with('.'))
        && psl::domain_str(domain).is_some()
}

impl Record {
    fn from_set_cookie(url: &Url, value: &str, now: i64) -> Option<Self> {
        if value.len() > 4096 {
            return None;
        }
        let cookie = Cookie::parse(value).ok()?;
        let secure = cookie.secure() == Some(true);
        let source = host(url);
        let name = cookie.name();
        if name.is_empty()
            || (secure && url.scheme() != "https")
            || (name.starts_with("__Secure-") && !secure)
            || (name.starts_with("__Host-")
                && (!secure || cookie.domain().is_some() || cookie.path() != Some("/")))
        {
            return None;
        }
        let (domain, host_only) = match cookie.domain().map(str::to_ascii_lowercase) {
            Some(d) if d == source => (
                d,
                source.parse::<IpAddr>().is_ok() || psl::domain_str(source).is_none(),
            ),
            Some(d) if !d.starts_with('.') && !d.ends_with('.') && subdomain(source, &d) => {
                (d, false)
            }
            Some(_) => return None,
            None => (source.to_owned(), true),
        };
        let path = cookie
            .path()
            .filter(|p| p.starts_with('/'))
            .unwrap_or_else(|| {
                url.path()
                    .rsplit_once('/')
                    .map(|(dir, _)| dir)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("/")
            });
        let expires = match cookie.max_age() {
            Some(age) => now.saturating_add(age.whole_seconds()).max(1),
            None => cookie
                .expires_datetime()
                .map_or(0, |date| date.unix_timestamp().max(1)),
        };
        Some(Self {
            domain,
            host_only,
            path: path.into(),
            name: name.into(),
            value: cookie.value().into(),
            expires,
            secure,
            http_only: cookie.http_only().unwrap_or(false),
        })
    }

    fn valid_at(&self, now: i64) -> bool {
        self.expires == 0 || self.expires > now
    }

    fn matches(&self, url: &Url) -> bool {
        let hostname = host(url);
        if self.secure && url.scheme() != "https" {
            return false;
        }
        if hostname != self.domain && (self.host_only || !subdomain(hostname, &self.domain)) {
            return false;
        }
        url.path().strip_prefix(&self.path).is_some_and(|suffix| {
            suffix.is_empty() || self.path.ends_with('/') || suffix.starts_with('/')
        })
    }

    fn same_key(&self, other: &Self) -> bool {
        self.name == other.name && self.path == other.path && self.domain == other.domain
    }
}

pub async fn save(ctx: &Context, url: &Url, values: &[String]) -> Result<(), String> {
    let now = (now_ms() / 1000) as i64;
    let updates: Vec<_> = values
        .iter()
        .filter_map(|s| Record::from_set_cookie(url, s, now))
        .collect();
    if updates.is_empty() {
        return Ok(());
    }
    let plain = url.scheme() != "https";
    records(ctx, FILE, &LOCK, move |rows: &mut Vec<Record>| {
        rows.retain(|r| r.valid_at(now));
        for item in updates {
            if plain && rows.iter().any(|r| r.secure && r.same_key(&item)) {
                continue;
            }
            rows.retain(|r| !r.same_key(&item));
            if item.valid_at(now) {
                rows.push(item);
            }
        }
        if rows.len() > MAX_JAR {
            rows.drain(..rows.len() - MAX_JAR);
        }
        Ok(((), true))
    })
    .await
}

pub async fn attach(ctx: &Context, url: &Url, headers: &mut HeaderMap) -> Result<(), String> {
    let url = url.clone();
    let cookies = records(ctx, FILE, &LOCK, move |rows: &mut Vec<Record>| {
        let now = (now_ms() / 1000) as i64;
        rows.retain(|r| r.valid_at(now) && r.matches(&url));
        rows.sort_by_key(|r| std::cmp::Reverse(r.path.len()));
        Ok((std::mem::take(rows), false))
    })
    .await?;
    // Explicit same-name cookies take priority for this request only.
    let mut values = headers
        .get_all(COOKIE)
        .iter()
        .map(|v| v.to_str().map(str::to_owned).map_err(|_| "无效 Cookie"))
        .collect::<Result<Vec<_>, _>>()?;
    let explicit: HashSet<_> = values
        .iter()
        .flat_map(|v| v.split(';'))
        .filter_map(|s| s.split_once('=').map(|(name, _)| name.trim().to_owned()))
        .collect();
    for c in cookies {
        if !explicit.contains(&c.name) {
            values.push(format!("{}={}", c.name, c.value));
        }
    }
    if !values.is_empty() {
        let header = HeaderValue::from_str(&values.join("; ")).map_err(|_| "无效 Cookie")?;
        headers.insert(COOKIE, header);
    }
    Ok(())
}

pub async fn list(ctx: &Context) -> Result<Value, String> {
    records(ctx, FILE, &LOCK, |rows: &mut Vec<Record>| {
        let now = (now_ms() / 1000) as i64;
        rows.retain(|r| r.valid_at(now));
        rows.sort_by(|a, b| (&a.domain, &a.path, &a.name).cmp(&(&b.domain, &b.path, &b.name)));
        Ok((
            serde_json::to_value(rows).map_err(|e| e.to_string())?,
            false,
        ))
    })
    .await
}

pub async fn delete(ctx: &Context, domain: &str, path: &str, name: &str) -> Result<Value, String> {
    let (domain, path, name) = (domain.to_owned(), path.to_owned(), name.to_owned());
    records(ctx, FILE, &LOCK, move |rows: &mut Vec<Record>| {
        rows.retain(|r| {
            !domain.is_empty()
                && (r.domain != domain || (!name.is_empty() && (r.name != name || r.path != path)))
        });
        Ok((Value::Null, true))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_suffix_and_path_matching() {
        let url = Url::parse("https://dev.example.co.uk/api/x").unwrap();
        for invalid in [
            "x=a; Domain=co.uk",
            "x=b; Domain=other.uk",
            "__Host-y=a; Path=/",
        ] {
            assert!(Record::from_set_cookie(&url, invalid, 20).is_none());
        }
        let item =
            Record::from_set_cookie(&url, "x=a; Domain=.example.co.uk; Secure; Max-Age=2", 20)
                .unwrap();
        assert!(item.matches(&Url::parse("https://test.example.co.uk/api/y").unwrap()));
        assert!(!item.matches(&Url::parse("http://test.example.co.uk/api").unwrap()));
        assert!(!item.matches(&Url::parse("https://test.example.co.uk/api2").unwrap()));
        assert!(item.valid_at(21));
        assert!(!item.valid_at(22));
    }

    #[test]
    fn ipv6_is_independent_of_port() {
        let url = Url::parse("http://[::1]:1234/").unwrap();
        let item = Record::from_set_cookie(&url, "x=a", 1).unwrap();
        assert_eq!(item.domain, "::1");
        assert!(item.matches(&Url::parse("http://[::1]/").unwrap()));
    }
}
