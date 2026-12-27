//! Login, logout and personal settings.

use std::time::Instant;

use askama::Template;
use axum::Form;
use axum::extract::{RawQuery, State};
use axum::http::header::SET_COOKIE;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect};
use serde::Deserialize;

use super::session::{self, SessionToken, SignedIn, WebUser};
use super::{Nav, Page, WebError, html, i18n};
use crate::AppState;
use crate::audit::{self, Reason, Service};
use crate::client::ClientAddr;
use crate::domain::accounts::{self, MIN_PASSPHRASE};
use crate::domain::{prefs, two_factor};

/// Web login failures allowed per address and per account in a window.
pub(super) const PER_ADDRESS: u32 = 10;
pub(super) const PER_ACCOUNT: u32 = 5;

pub async fn home(State(st): State<AppState>, user: Option<SignedIn>) -> Redirect {
    Redirect::to(match user {
        Some(SignedIn(u)) if u.must_enroll(&st) => "/settings/two-factor",
        Some(_) => "/calendar",
        None => "/login",
    })
}

#[derive(Template)]
#[template(path = "login.html")]
struct LoginPage {
    name: String,
    error: Option<&'static str>,
    t: &'static i18n::T,
    lang: &'static str,
}

/// Before login the browser's language decides (decision 35).
fn browser_lang(headers: &HeaderMap) -> (&'static i18n::T, &'static str) {
    let l = i18n::lang(None, headers);
    (i18n::t(l), i18n::code(l))
}

pub async fn login_page(headers: HeaderMap) -> Page {
    let (t, lang) = browser_lang(&headers);
    html(LoginPage { name: String::new(), error: None, t, lang })
}

#[derive(Deserialize)]
pub struct LoginForm {
    name: String,
    passphrase: String,
    /// "Keep me signed in on this device": present when ticked.
    #[serde(default)]
    remember: Option<String>,
}

/// The account's budget. No name is longer than 64, so a longer one only
/// needs a key, not all its text.
fn account_key(name: &str) -> String {
    format!("web-user:{}", name.trim().to_ascii_lowercase().chars().take(65).collect::<String>())
}

/// Check a passphrase or a code against the address's and one account's
/// budget. Each attempt counts before `check` runs (so guesses sent at the
/// same moment cannot all slip in, and a blocked guesser costs no CPU) and
/// goes back when it was right or the check itself failed. `Ok(None)`: no
/// attempts left, `check` never ran. Refusals go to the audit log.
pub(super) async fn attempt<T>(
    st: &AppState,
    addr: &ClientAddr,
    account: &str,
    service: Service,
    check: impl Future<Output = crate::domain::Result<Option<T>>>,
) -> Result<Option<Option<T>>, WebError> {
    let address = addr.key("web");
    if !st.throttle.take(&[(&address, PER_ADDRESS), (account, PER_ACCOUNT)], Instant::now()) {
        audit::auth_failure(service, Reason::Throttled, addr.0);
        return Ok(None);
    }
    let found = check.await;
    match &found {
        Ok(Some(_)) => {
            st.throttle.give_back(&address);
            st.throttle.clear(account);
        }
        Ok(None) => audit::auth_failure(service, Reason::Wrong, addr.0),
        Err(_) => {
            st.throttle.give_back(&address);
            st.throttle.give_back(account);
        }
    }
    Ok(Some(found?))
}

/// Someone signed in proves again who they are before a security setting
/// changes. The same budgets as a login: a stolen session must not get to
/// guess the passphrase or a code without end.
pub(super) async fn confirm_identity<T>(
    st: &AppState,
    user: &WebUser,
    addr: &ClientAddr,
    service: Service,
    check: impl Future<Output = crate::domain::Result<Option<T>>>,
) -> Result<Option<T>, WebError> {
    attempt(st, addr, &format!("web-confirm:{}", user.id()), service, check)
        .await?
        .ok_or_else(|| WebError::new(StatusCode::TOO_MANY_REQUESTS, i18n::t(user.lang).too_many_logins))
}

pub async fn login(State(st): State<AppState>, addr: ClientAddr, headers: HeaderMap, Form(f): Form<LoginForm>) -> Page {
    let (t, lang) = browser_lang(&headers);
    let again = |error, status| -> Page {
        let mut r = html(LoginPage { name: f.name.clone(), error: Some(error), t, lang })?;
        *r.status_mut() = status;
        Ok(r)
    };
    let check = accounts::check_login(&st.pool, &f.name, &f.passphrase);
    let Some(found) = attempt(&st, &addr, &account_key(&f.name), Service::Web, check).await? else {
        return again(t.too_many_logins, StatusCode::TOO_MANY_REQUESTS);
    };
    match found {
        Some(user) => {
            // With two-factor on, the passphrase only opens the code page.
            let persistent = f.remember.is_some();
            if accounts::get(&st.pool, user).await?.has_totp {
                let token = accounts::create_pending_session(&st.pool, user, persistent).await?;
                return Ok((
                    [(SET_COOKIE, session::pending_cookie(&token, st.cookie_secure))],
                    Redirect::to("/login/code"),
                )
                    .into_response());
            }
            let token = accounts::create_session(&st.pool, user, persistent).await?;
            Ok((
                [(SET_COOKIE, session::session_cookie(&token, st.cookie_secure, persistent))],
                Redirect::to("/calendar"),
            )
                .into_response())
        }
        // The same answer for an unknown name, a disabled account, no
        // passphrase yet and a wrong passphrase.
        None => again(t.wrong_login, StatusCode::UNAUTHORIZED),
    }
}

/// Ends whatever session the cookie holds (also a pending or a
/// not-yet-set-up one).
pub async fn logout(State(st): State<AppState>, SessionToken(token): SessionToken) -> Page {
    if let Some(t) = token {
        accounts::end_session(&st.pool, &t).await?;
    }
    Ok(([(SET_COOKIE, session::cookie("", 0, st.cookie_secure))], Redirect::to("/login")).into_response())
}

#[derive(Template)]
#[template(path = "settings.html")]
struct SettingsPage {
    nav: Nav,
    name: String,
    display_name: String,
    min: usize,
    saved: Option<&'static str>,
    has_totp: bool,
    totp_required: bool,
    codes_left: i64,
    /// `browser`, `en` or `nl`.
    language: &'static str,
    theme: &'static str,
    timezone: String,
    zones: Vec<&'static str>,
    week_start: i16,
    clock_24h: bool,
}

pub async fn settings(State(st): State<AppState>, user: WebUser, RawQuery(q): RawQuery) -> Page {
    let a = i18n::a(user.lang);
    let saved = match q.as_deref() {
        Some("recovery=used") => Some(a.recovery_used),
        Some("saved=preferences") => Some(a.prefs_saved),
        _ => None,
    };
    settings_page(&st, &user, saved).await
}

/// Every IANA zone, for the picker.
fn zones() -> Vec<&'static str> {
    let mut v: Vec<&'static str> = chrono_tz::TZ_VARIANTS.iter().map(|z| z.name()).collect();
    v.sort_unstable();
    v
}

pub async fn settings_page(st: &AppState, user: &WebUser, saved: Option<&'static str>) -> Page {
    let codes_left =
        if user.account.has_totp { two_factor::unused_recovery_codes(&st.pool, user.id()).await? } else { 0 };
    let s = prefs::settings(&st.pool, user.id()).await?;
    html(SettingsPage {
        nav: Nav::new(st, user, "settings"),
        name: user.account.name.clone(),
        display_name: user.account.display_name.clone(),
        min: MIN_PASSPHRASE,
        saved,
        has_totp: user.account.has_totp,
        totp_required: st.two_factor.required_for(user.account.is_admin),
        codes_left,
        language: match s.language.as_deref() {
            Some("en") => "en",
            Some("nl") => "nl",
            _ => "browser",
        },
        theme: super::theme(&s.theme),
        timezone: s.timezone.unwrap_or_else(|| st.default_timezone.name().to_string()),
        zones: zones(),
        week_start: s.week_start,
        clock_24h: s.clock_24h,
    })
}

#[derive(Deserialize)]
pub struct PreferencesForm {
    language: String,
    theme: String,
    timezone: String,
    week_start: i16,
    clock: String,
}

/// Language, theme, time zone, week start and clock (decisions 35, 36).
pub async fn save_preferences(State(st): State<AppState>, user: WebUser, Form(f): Form<PreferencesForm>) -> Page {
    let change = prefs::SettingsChange {
        timezone: Some(f.timezone),
        language: Some(match f.language.as_str() {
            "en" | "nl" => Some(f.language.clone()),
            _ => None,
        }),
        theme: Some(f.theme),
        week_start: Some(f.week_start),
        clock_24h: Some(f.clock != "12"),
    };
    prefs::update_settings(&st.pool, user.id(), &change).await?;
    Ok(Redirect::to("/settings?saved=preferences").into_response())
}

#[derive(Deserialize)]
pub struct ProfileForm {
    display_name: String,
}

pub async fn save_profile(State(st): State<AppState>, user: WebUser, Form(f): Form<ProfileForm>) -> Page {
    accounts::set_display_name(&st.pool, user.id(), &f.display_name).await?;
    Ok(Redirect::to("/settings").into_response())
}

#[derive(Deserialize)]
pub struct PassphraseForm {
    current: String,
    new: String,
    repeat: String,
}

/// Changing the passphrase ends every session, this one included, and
/// starts a fresh one here, so other browsers are signed out.
pub async fn change_passphrase(
    State(st): State<AppState>,
    user: WebUser,
    addr: ClientAddr,
    Form(f): Form<PassphraseForm>,
) -> Page {
    if f.new != f.repeat {
        return Err(WebError::bad(i18n::a(user.lang).err_passphrases_differ));
    }
    let current = async { Ok(accounts::passphrase_matches(&st.pool, user.id(), &f.current).await?.then_some(())) };
    if confirm_identity(&st, &user, &addr, Service::Web, current).await?.is_none() {
        return Err(WebError::new(StatusCode::FORBIDDEN, i18n::a(user.lang).err_current_wrong));
    }
    // The new session keeps this one's "keep me signed in" choice; read
    // first, because the change ends this session too.
    let persistent = accounts::session_persistent(&st.pool, &user.token).await?;
    accounts::set_passphrase(&st.pool, user.id(), &f.new).await?;
    let token = accounts::create_session(&st.pool, user.id(), persistent).await?;
    let mut r = settings_page(&st, &user, Some(i18n::a(user.lang).passphrase_changed)).await?;
    if let Ok(v) = session::session_cookie(&token, st.cookie_secure, persistent).parse() {
        r.headers_mut().insert(SET_COOKIE, v);
    }
    Ok(r)
}
