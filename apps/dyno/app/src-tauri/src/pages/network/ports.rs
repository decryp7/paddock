//! What usually runs behind a well-known port. A short list to read by, not what was found there.

const NAMES: [(u16, &str); 42] = [
    (20, "FTP data"),
    (21, "FTP"),
    (22, "SSH"),
    (23, "Telnet"),
    (25, "SMTP"),
    (53, "DNS"),
    (67, "DHCP"),
    (68, "DHCP"),
    (80, "HTTP"),
    (110, "POP3"),
    (123, "NTP"),
    (135, "RPC"),
    (137, "NetBIOS"),
    (139, "NetBIOS"),
    (143, "IMAP"),
    (161, "SNMP"),
    (389, "LDAP"),
    (443, "HTTPS"),
    (445, "SMB"),
    (465, "SMTPS"),
    (514, "Syslog"),
    (587, "SMTP"),
    (631, "IPP"),
    (636, "LDAPS"),
    (853, "DNS over TLS"),
    (993, "IMAPS"),
    (995, "POP3S"),
    (1433, "SQL Server"),
    (1883, "MQTT"),
    (3000, "Dev server"),
    (3306, "MySQL"),
    (3389, "RDP"),
    (5000, "Dev server"),
    (5353, "mDNS"),
    (5432, "PostgreSQL"),
    (5900, "VNC"),
    (6379, "Redis"),
    (8000, "HTTP alt"),
    (8080, "HTTP alt"),
    (8443, "HTTPS alt"),
    (9229, "Node inspector"),
    (27017, "MongoDB"),
];

/// "443, HTTPS", or the number alone.
pub(super) fn service(port: u16) -> String {
    match NAMES.iter().find(|(known, _)| *known == port) {
        Some((_, name)) => format!("{port}, {name}"),
        None => port.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_port_has_its_name_and_another_one_only_its_number() {
        assert_eq!(service(443), "443, HTTPS");
        assert_eq!(service(27017), "27017, MongoDB");
        assert_eq!(service(50123), "50123");
        assert!(NAMES.is_sorted_by_key(|(port, _)| *port), "each stands there once, in order");
    }
}
