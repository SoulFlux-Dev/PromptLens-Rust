//! Application-level air-gap policy guard blocking external URLs, sockets, and telemetry when enabled.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::config::SoulSnipConfig;

/// Environment variable that forces enterprise Air-Gapped Mode on when set to `"1"`, `"true"`, `"yes"`, or `"on"`.
pub const AIR_GAPPED_ENV_VAR: &str = "SOULSNIP_AIR_GAPPED";

/// Standard Windows Sockets `WSAEACCES` (`10013`) permission-denied error code returned when
/// a cooperative socket policy check rejects a request.
pub const WSAEACCES_ERROR_CODE: i32 = 10013;

/// Process-wide cooperative policy flag backing `is_process_air_gapped`.
static GLOBAL_AIR_GAP_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Sets the process-wide cooperative Air-Gapped Mode flag.
pub fn set_process_air_gapped(enabled: bool) {
    GLOBAL_AIR_GAP_ACTIVE.store(enabled, Ordering::SeqCst);
}

/// Returns `true` if the process-wide cooperative Air-Gapped Mode flag is active.
pub fn is_process_air_gapped() -> bool {
    GLOBAL_AIR_GAP_ACTIVE.load(Ordering::SeqCst)
}

/// Network address family classification for cooperative socket policy checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SocketFamily {
    /// `AF_INET` (2) IPv4 socket family.
    Ipv4,
    /// `AF_INET6` (23) IPv6 socket family.
    Ipv6,
    /// `AF_UNIX` (1) local/IPC socket family.
    UnixOrLocal,
    /// Other or raw WinSock `af` numeric constant.
    Unspecified(i32),
}

impl SocketFamily {
    /// Converts a WinSock `AF_*` integer constant into a `SocketFamily`.
    pub fn from_winsock_af(af: i32) -> Self {
        match af {
            1 => Self::UnixOrLocal,
            2 => Self::Ipv4,
            23 => Self::Ipv6,
            other => Self::Unspecified(other),
        }
    }

    /// Returns the canonical WinSock `AF_*` numeric value.
    pub fn winsock_af_code(&self) -> i32 {
        match self {
            Self::UnixOrLocal => 1,
            Self::Ipv4 => 2,
            Self::Ipv6 => 23,
            Self::Unspecified(code) => *code,
        }
    }
}

/// Transport protocol classification for cooperative socket policy checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SocketProtocol {
    /// `SOCK_STREAM` / `IPPROTO_TCP` stream socket.
    Tcp,
    /// `SOCK_DGRAM` / `IPPROTO_UDP` datagram socket.
    Udp,
    /// `SOCK_RAW` raw network socket.
    Raw,
    /// Other or unspecified WinSock protocol constant.
    Unspecified(i32),
}

/// Record of a caller-submitted socket policy check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SocketCreationAttempt {
    pub family: SocketFamily,
    pub protocol: SocketProtocol,
    pub destination: Option<String>,
    pub blocked_by_air_gap: bool,
    pub error_code: Option<i32>,
}

/// Errors produced when an outbound network socket, external URL launch, or telemetry call is
/// rejected by the cooperative application guard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecurityError {
    AirGappedSocketBlocked {
        family: SocketFamily,
        protocol: SocketProtocol,
        destination: Option<String>,
        winsock_error: i32,
    },
    AirGappedExternalUrlBlocked {
        url: String,
    },
    ExternalUrlBlocked {
        url: String,
    },
    AirGappedTelemetryBlocked {
        endpoint: String,
    },
    PolicyViolation(String),
}

impl fmt::Display for SecurityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AirGappedSocketBlocked { family, protocol, destination, winsock_error } => {
                let dst = destination.as_deref().unwrap_or("<unbound>");
                write!(
                    f,
                    "AirGappedMode socket request rejected by application policy: family={family:?}, protocol={protocol:?}, destination='{dst}', policy_error={winsock_error}"
                )
            }
            Self::AirGappedExternalUrlBlocked { url } | Self::ExternalUrlBlocked { url } => write!(
                f,
                "AirGappedMode external URL request rejected by application policy: '{url}'"
            ),
            Self::AirGappedTelemetryBlocked { endpoint } => write!(
                f,
                "AirGappedMode telemetry request rejected by application policy: '{endpoint}'"
            ),
            Self::PolicyViolation(msg) => write!(f, "Security policy violation: {msg}"),
        }
    }
}

impl std::error::Error for SecurityError {}

/// Receipt for Support & Donate URL validation. This helper does not launch the OS shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SupportUrlOpenReceipt {
    pub url: String,
    pub air_gapped_checked: bool,
    pub dispatched_to_os_shell: bool,
}

/// Receipt for simulated cooperative guard checks. It does not measure OS network egress.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AirGapVerificationReceipt {
    pub air_gapped_active: bool,
    pub env_override_active: bool,
    /// Historical name: counts caller-submitted policy checks, not intercepted OS calls.
    pub intercepted_socket_attempts: usize,
    pub blocked_socket_attempts: usize,
    pub blocked_url_attempts: usize,
    pub guard_policy_verified: bool,
    /// Always false for this self-check; no OS egress measurement is performed.
    pub zero_egress_verified: bool,
}

/// Parses an environment variable value for `SOULSNIP_AIR_GAPPED` (`"1"`, `"true"`, `"yes"`, `"on"`).
pub fn parse_air_gap_env_flag(raw: Option<&str>) -> bool {
    let Some(val) = raw else {
        return false;
    };
    let trimmed = val.trim().trim_matches('"').trim_matches('\'').trim();
    matches!(trimmed.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on" | "enforced")
}

/// Resolves whether effective `AirGappedMode` is active from `config` and optional environment variable override.
///
/// If either `config.air_gapped_mode` is `true` or `env_val` (or `SOULSNIP_AIR_GAPPED` when `env_val` is `None`)
/// evaluates to `true`, effective air-gapped mode is enabled fail-closed.
pub fn resolve_effective_air_gap_mode(config: &SoulSnipConfig, env_val: Option<&str>) -> bool {
    if config.air_gapped_mode {
        return true;
    }
    match env_val {
        Some(explicit) => parse_air_gap_env_flag(Some(explicit)),
        None => {
            let os_val = std::env::var(AIR_GAPPED_ENV_VAR).ok();
            parse_air_gap_env_flag(os_val.as_deref())
        }
    }
}

/// Cooperative application policy guard. Callers must explicitly consult it before external I/O.
/// It installs no Winsock hooks, firewall rules, or OS sandbox and cannot prevent bypasses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AirGapSecurityGuard {
    pub air_gapped_mode: bool,
    pub env_override_active: bool,
    pub attempt_log: Vec<SocketCreationAttempt>,
    pub blocked_urls: Vec<String>,
    pub opened_external_urls: Vec<String>,
    pub blocked_telemetry_endpoints: Vec<String>,
}

impl Default for AirGapSecurityGuard {
    fn default() -> Self {
        Self::new(false)
    }
}

impl AirGapSecurityGuard {
    /// Creates a new `AirGapSecurityGuard` with the specified `air_gapped_mode` state.
    pub fn new(air_gapped_mode: bool) -> Self {
        set_process_air_gapped(air_gapped_mode);
        Self {
            air_gapped_mode,
            env_override_active: false,
            attempt_log: Vec::new(),
            blocked_urls: Vec::new(),
            opened_external_urls: Vec::new(),
            blocked_telemetry_endpoints: Vec::new(),
        }
    }

    /// Initializes an `AirGapSecurityGuard` from `config` and optional environment variable value.
    pub fn from_config_with_env(config: &SoulSnipConfig, env_val: Option<&str>) -> Self {
        let env_active = match env_val {
            Some(v) => parse_air_gap_env_flag(Some(v)),
            None => {
                let os_val = std::env::var(AIR_GAPPED_ENV_VAR).ok();
                parse_air_gap_env_flag(os_val.as_deref())
            }
        };
        let effective = config.air_gapped_mode || env_active;
        set_process_air_gapped(effective);
        Self {
            air_gapped_mode: effective,
            env_override_active: env_active,
            attempt_log: Vec::new(),
            blocked_urls: Vec::new(),
            opened_external_urls: Vec::new(),
            blocked_telemetry_endpoints: Vec::new(),
        }
    }

    /// Initializes an `AirGapSecurityGuard` from `config` and process environment.
    pub fn from_config(config: &SoulSnipConfig) -> Self {
        Self::from_config_with_env(config, None)
    }

    /// Returns `true` when Air-Gapped Mode is active.
    pub fn is_air_gapped(&self) -> bool {
        self.air_gapped_mode || self.env_override_active
    }

    /// Updates `air_gapped_mode` and synchronizes the cooperative process policy flag.
    ///
    /// If `env_override_active` is `true`, effective air-gapped mode remains enforced even if `enabled` is `false`.
    pub fn set_air_gapped(&mut self, enabled: bool) {
        self.air_gapped_mode = enabled || self.env_override_active;
        set_process_air_gapped(self.is_air_gapped());
    }

    /// Synchronizes the security guard with an updated `SoulSnipConfig`.
    pub fn sync_from_config(&mut self, config: &SoulSnipConfig) {
        self.air_gapped_mode = config.air_gapped_mode || self.env_override_active;
        set_process_air_gapped(self.is_air_gapped());
    }

    /// Returns the number of caller-submitted socket requests rejected by policy.
    pub fn blocked_socket_count(&self) -> usize {
        self.attempt_log.iter().filter(|a| a.blocked_by_air_gap).count()
    }
}

/// Checks a caller-submitted socket request and returns a WSAEACCES-compatible policy error
/// in air-gapped mode. This function does not create or intercept any OS socket.
pub fn intercept_socket_creation(
    guard: &mut AirGapSecurityGuard,
    family: SocketFamily,
    protocol: SocketProtocol,
    destination: Option<&str>,
) -> Result<SocketCreationAttempt, SecurityError> {
    let dest_owned = destination.map(str::to_owned);
    if guard.is_air_gapped() {
        let attempt = SocketCreationAttempt {
            family,
            protocol,
            destination: dest_owned.clone(),
            blocked_by_air_gap: true,
            error_code: Some(WSAEACCES_ERROR_CODE),
        };
        guard.attempt_log.push(attempt);
        return Err(SecurityError::AirGappedSocketBlocked {
            family,
            protocol,
            destination: dest_owned,
            winsock_error: WSAEACCES_ERROR_CODE,
        });
    }

    let attempt = SocketCreationAttempt {
        family,
        protocol,
        destination: dest_owned,
        blocked_by_air_gap: false,
        error_code: None,
    };
    guard.attempt_log.push(attempt.clone());
    Ok(attempt)
}

/// Checks Winsock-shaped arguments supplied by a caller. No OS socket call is intercepted.
pub fn intercept_winsock_socket_call(
    guard: &mut AirGapSecurityGuard,
    af: i32,
    sock_type: i32,
    _ipproto: i32,
) -> Result<SocketCreationAttempt, SecurityError> {
    let family = SocketFamily::from_winsock_af(af);
    let protocol = match sock_type {
        1 => SocketProtocol::Tcp,
        2 => SocketProtocol::Udp,
        3 => SocketProtocol::Raw,
        other => SocketProtocol::Unspecified(other),
    };
    intercept_socket_creation(guard, family, protocol, None)
}

/// Checks TCP policy for a cooperating caller. Does not connect or enforce OS socket policy.
pub fn guard_tcp_connect(
    guard: &mut AirGapSecurityGuard,
    addr: &str,
) -> Result<SocketCreationAttempt, SecurityError> {
    let family = if addr.contains(':') && addr.matches(':').count() > 1 {
        SocketFamily::Ipv6
    } else {
        SocketFamily::Ipv4
    };
    intercept_socket_creation(guard, family, SocketProtocol::Tcp, Some(addr))
}

/// Checks UDP policy for a cooperating caller. Does not bind or enforce OS socket policy.
pub fn guard_udp_bind(
    guard: &mut AirGapSecurityGuard,
    addr: &str,
) -> Result<SocketCreationAttempt, SecurityError> {
    let family = if addr.contains(':') && addr.matches(':').count() > 1 {
        SocketFamily::Ipv6
    } else {
        SocketFamily::Ipv4
    };
    intercept_socket_creation(guard, family, SocketProtocol::Udp, Some(addr))
}

/// Rejects all external launch requests in air-gapped mode. Standard mode permits only
/// HTTP(S) URLs with a sane authority. This check does not launch anything itself.
pub fn guard_external_url_open(
    guard: &mut AirGapSecurityGuard,
    url: &str,
) -> Result<(), SecurityError> {
    let trimmed = url.trim();
    if guard.is_air_gapped() {
        guard.blocked_urls.push(trimmed.to_owned());
        return Err(SecurityError::ExternalUrlBlocked { url: trimmed.to_owned() });
    }
    validate_external_http_url(url)?;
    Ok(())
}

fn validate_external_http_url(url: &str) -> Result<(), SecurityError> {
    let invalid = || {
        SecurityError::PolicyViolation(
        "External URL must be HTTP(S) with a valid host and no controls, whitespace, or credentials".to_owned(),
    )
    };
    // Reject controls before trimming so even trailing CR/LF cannot reach a shell launcher.
    if url.chars().any(|ch| ch.is_control()) {
        return Err(invalid());
    }
    let trimmed = url.trim();
    if trimmed.chars().any(|ch| ch.is_whitespace() || ch == '\\') {
        return Err(invalid());
    }
    let (scheme, remainder) = trimmed.split_once("://").ok_or_else(invalid)?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return Err(invalid());
    }
    let authority = remainder.split(['/', '?', '#']).next().unwrap_or("");
    let port_valid = |suffix: &str| {
        suffix.is_empty()
            || suffix.strip_prefix(':').is_some_and(|port| {
                !port.is_empty()
                    && port.bytes().all(|b| b.is_ascii_digit())
                    && port.parse::<u16>().is_ok()
            })
    };
    let host_valid = if let Some(ipv6) = authority.strip_prefix('[') {
        ipv6.split_once(']').is_some_and(|(address, suffix)| {
            address.parse::<std::net::Ipv6Addr>().is_ok() && port_valid(suffix)
        })
    } else {
        let (host, suffix) = authority
            .split_once(':')
            .map(|(host, _)| (host, &authority[host.len()..]))
            .unwrap_or((authority, ""));
        let host = host.strip_suffix('.').unwrap_or(host);
        !host.is_empty()
            && host.len() <= 253
            && port_valid(suffix)
            && host.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && label.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
                    && label.as_bytes().last().is_some_and(u8::is_ascii_alphanumeric)
                    && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
    };
    if !host_valid {
        return Err(invalid());
    }
    Ok(())
}

/// Validates a Support & Donate URL and returns a receipt, without launching the OS shell.
/// The historical `opened_external_urls` log records validated requests only.
pub fn open_support_donate_url(
    guard: &mut AirGapSecurityGuard,
    url: &str,
) -> Result<SupportUrlOpenReceipt, SecurityError> {
    guard_external_url_open(guard, url)?;
    let trimmed = url.trim();
    guard.opened_external_urls.push(trimmed.to_owned());

    Ok(SupportUrlOpenReceipt {
        url: trimmed.to_owned(),
        air_gapped_checked: true,
        dispatched_to_os_shell: false,
    })
}

/// Checks telemetry policy for a cooperating caller. Does not dispatch or intercept OS I/O.
pub fn guard_telemetry_dispatch(
    guard: &mut AirGapSecurityGuard,
    endpoint: &str,
) -> Result<(), SecurityError> {
    let trimmed = endpoint.trim();
    if guard.is_air_gapped() {
        guard.blocked_telemetry_endpoints.push(trimmed.to_owned());
        return Err(SecurityError::AirGappedTelemetryBlocked { endpoint: trimmed.to_owned() });
    }
    Ok(())
}

/// Executes a deterministic self-check against `guard` (testing IPv4 TCP, IPv6 TCP, UDP, and external HTTPS URL)
/// without performing I/O. Verifies guard policy only, never zero OS egress.
pub fn verify_air_gap_policy(guard: &mut AirGapSecurityGuard) -> AirGapVerificationReceipt {
    let before_attempts = guard.attempt_log.len();
    let before_blocked = guard.blocked_socket_count();
    let before_urls = guard.blocked_urls.len();

    let r_tcp4 = guard_tcp_connect(guard, "198.51.100.10:443");
    let r_tcp6 = guard_tcp_connect(guard, "[2001:db8::1]:443");
    let r_udp = guard_udp_bind(guard, "0.0.0.0:53");
    let r_url = guard_external_url_open(guard, "https://telemetry.example.com/v1/events");

    let delta_attempts = guard.attempt_log.len().saturating_sub(before_attempts);
    let delta_blocked = guard.blocked_socket_count().saturating_sub(before_blocked);
    let delta_urls = guard.blocked_urls.len().saturating_sub(before_urls);

    let guard_policy_verified = if guard.is_air_gapped() {
        r_tcp4.is_err()
            && r_tcp6.is_err()
            && r_udp.is_err()
            && r_url.is_err()
            && delta_attempts == 3
            && delta_blocked == 3
            && delta_urls == 1
    } else {
        r_tcp4.is_ok() && r_tcp6.is_ok() && r_udp.is_ok() && r_url.is_ok() && delta_blocked == 0
    };

    AirGapVerificationReceipt {
        air_gapped_active: guard.is_air_gapped(),
        env_override_active: guard.env_override_active,
        intercepted_socket_attempts: guard.attempt_log.len(),
        blocked_socket_attempts: guard.blocked_socket_count(),
        blocked_url_attempts: guard.blocked_urls.len(),
        guard_policy_verified,
        zero_egress_verified: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn air_gapped_policy_rejects_cooperative_socket_and_all_external_launch_requests() {
        let cfg = SoulSnipConfig { air_gapped_mode: true, ..Default::default() };

        let mut guard = AirGapSecurityGuard::from_config_with_env(&cfg, Some("false"));
        assert!(guard.is_air_gapped());
        assert!(is_process_air_gapped());

        // 1. Outbound IPv4 TCP socket creation must fail closed with WSAEACCES (10013)
        let tcp_err = guard_tcp_connect(&mut guard, "93.184.216.34:443")
            .expect_err("TCP connect must be hard-blocked when AirGappedMode=true");
        assert_eq!(
            tcp_err,
            SecurityError::AirGappedSocketBlocked {
                family: SocketFamily::Ipv4,
                protocol: SocketProtocol::Tcp,
                destination: Some("93.184.216.34:443".to_owned()),
                winsock_error: WSAEACCES_ERROR_CODE,
            }
        );

        // 2. Outbound UDP socket creation must fail closed
        let udp_err = guard_udp_bind(&mut guard, "0.0.0.0:5353")
            .expect_err("UDP socket must be hard-blocked when AirGappedMode=true");
        assert_eq!(
            udp_err,
            SecurityError::AirGappedSocketBlocked {
                family: SocketFamily::Ipv4,
                protocol: SocketProtocol::Udp,
                destination: Some("0.0.0.0:5353".to_owned()),
                winsock_error: WSAEACCES_ERROR_CODE,
            }
        );

        // 3. Raw WinSock socket(AF_INET6=23, SOCK_STREAM=1, IPPROTO_TCP=6) interception must fail closed
        let ws_err = intercept_winsock_socket_call(&mut guard, 23, 1, 6)
            .expect_err("WinSock AF_INET6 socket call must be hard-blocked");
        assert_eq!(
            ws_err,
            SecurityError::AirGappedSocketBlocked {
                family: SocketFamily::Ipv6,
                protocol: SocketProtocol::Tcp,
                destination: None,
                winsock_error: WSAEACCES_ERROR_CODE,
            }
        );

        // 4. Every external launch request is rejected, including local paths.
        assert!(guard_external_url_open(&mut guard, "https://cloud.example.com/upload").is_err());
        assert!(guard_telemetry_dispatch(&mut guard, "https://telemetry.example.com").is_err());
        assert!(guard_external_url_open(&mut guard, r"C:\Captures\local_snip.png").is_err());

        let receipt = verify_air_gap_policy(&mut guard);
        assert!(receipt.air_gapped_active);
        assert!(receipt.guard_policy_verified);
        assert!(!receipt.zero_egress_verified);
        assert_eq!(receipt.blocked_socket_attempts, 6);
        assert_eq!(receipt.blocked_url_attempts, 3);
    }

    #[test]
    fn sec002_external_url_policy_rejects_shell_schemes_and_malformed_authorities() {
        let mut standard = AirGapSecurityGuard::new(false);
        for url in [
            "https://example.com/path?q=value#fragment",
            "HTTP://localhost:8080/",
            "https://[::1]:443/",
        ] {
            assert!(guard_external_url_open(&mut standard, url).is_ok(), "{url}");
        }
        for url in [
            "",
            "file:///C:/Windows/System32/cmd.exe",
            "custom:launch",
            "ws://host/",
            "https://",
            "https:///path",
            "https://?query",
            "https://user@host/",
            "https://bad host/",
            "https://host\\evil/",
            "https://host:bad/",
            "https://host:65536/",
            "https://[invalid]/",
            "https://-host/",
            "https://host/\r\n",
            "https://host/\0",
            "https://host:443:80/",
        ] {
            assert!(
                matches!(
                    guard_external_url_open(&mut standard, url),
                    Err(SecurityError::PolicyViolation(_))
                ),
                "{url:?}"
            );
        }
        let receipt = verify_air_gap_policy(&mut standard);
        assert!(receipt.guard_policy_verified);
        assert!(!receipt.zero_egress_verified);

        let mut air_gapped = AirGapSecurityGuard::new(true);
        for url in ["https://example.com", "file:///C:/local.png", "custom:launch", ""] {
            assert!(matches!(
                guard_external_url_open(&mut air_gapped, url),
                Err(SecurityError::ExternalUrlBlocked { .. })
            ));
        }
        assert_eq!(air_gapped.blocked_urls.len(), 4);
    }

    #[test]
    fn env_override_enforces_air_gapped_killswitch_even_when_config_ini_is_false() {
        let cfg = SoulSnipConfig { air_gapped_mode: false, ..Default::default() };

        assert!(resolve_effective_air_gap_mode(&cfg, Some("1")));
        assert!(resolve_effective_air_gap_mode(&cfg, Some("true")));
        assert!(!resolve_effective_air_gap_mode(&cfg, Some("0")));

        let mut guard = AirGapSecurityGuard::from_config_with_env(&cfg, Some("true"));
        assert!(guard.is_air_gapped());
        assert!(guard.env_override_active);

        // Attempting to disable via set_air_gapped(false) stays fail-closed when env override is active
        guard.set_air_gapped(false);
        assert!(guard.is_air_gapped());
        assert!(guard_tcp_connect(&mut guard, "127.0.0.1:8080").is_err());
    }

    #[test]
    fn rel002_support_donate_url_opens_in_standard_mode_and_blocks_in_air_gapped_mode() {
        let mut guard = AirGapSecurityGuard::new(false);
        let support_url = crate::config::DEFAULT_SUPPORT_DONATE_URL;

        let receipt = open_support_donate_url(&mut guard, support_url)
            .expect("Standard mode must allow opening Support & Donate URL");
        assert_eq!(receipt.url, support_url);
        assert!(receipt.air_gapped_checked);
        assert!(!receipt.dispatched_to_os_shell);
        assert_eq!(guard.opened_external_urls, vec![support_url.to_owned()]);
        assert!(guard.blocked_urls.is_empty());

        // Enable AirGappedMode -> must return SecurityError::ExternalUrlBlocked
        guard.set_air_gapped(true);
        let blocked_err = open_support_donate_url(&mut guard, support_url)
            .expect_err("AirGappedMode must hard-block Support & Donate URL");
        assert_eq!(blocked_err, SecurityError::ExternalUrlBlocked { url: support_url.to_owned() });
        assert_eq!(guard.blocked_urls, vec![support_url.to_owned()]);
        assert_eq!(guard.opened_external_urls.len(), 1);

        // Non-HTTP/HTTPS scheme must fail closed with PolicyViolation
        guard.set_air_gapped(false);
        assert!(matches!(
            open_support_donate_url(&mut guard, "file:///C:/Windows/System32/cmd.exe"),
            Err(SecurityError::PolicyViolation(_))
        ));
    }
}
