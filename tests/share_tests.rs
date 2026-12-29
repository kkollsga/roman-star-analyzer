use roman_star_analyzer::share::{is_official_stsci_uri, is_valid_handle};

#[test]
fn share_security_validators_reject_spoofed_urls_and_unsafe_handles() {
    assert!(is_valid_handle("citizen_sci-42"));
    assert!(is_valid_handle("a"));
    assert!(!is_valid_handle(""));
    assert!(!is_valid_handle("a".repeat(25).as_str()));
    assert!(!is_valid_handle("../evil"));
    assert!(!is_valid_handle("<script>alert(1)</script>"));
    assert!(!is_valid_handle("name with space"));

    assert!(is_official_stsci_uri(
        "https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/r0105402002001002001_0001_wfi01_f146_cal.asdf"
    ));
    assert!(!is_official_stsci_uri(
        "http://stpubdata.s3.amazonaws.com/roman/public/1054/L2/test.asdf"
    ));
    assert!(!is_official_stsci_uri("file:///etc/passwd.asdf"));
    assert!(!is_official_stsci_uri(
        "https://evil.example.com/roman/public/1054/L2/test.asdf"
    ));
    assert!(!is_official_stsci_uri(
        "https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/../secret.asdf"
    ));
    assert!(!is_official_stsci_uri(
        "https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/test.asdf?foo=bar"
    ));
}
