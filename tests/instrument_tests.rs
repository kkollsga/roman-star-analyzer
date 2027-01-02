use roman_star_analyzer::instrument::InstrumentProfile;
use std::path::Path;

#[test]
fn embedded_and_disk_roman_wfi_profiles_match_and_validate() {
    let embedded = InstrumentProfile::roman_wfi();
    let disk_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("instruments")
        .join("roman-wfi.json");
    let loaded = InstrumentProfile::load(&disk_path).expect("instruments/roman-wfi.json must load");
    assert_eq!(*embedded, loaded);
    assert_eq!(embedded.digest(), loaded.digest());
    assert_eq!(embedded.id, "roman-wfi");
    assert_eq!(embedded.detector.width_px, 4088);
    assert_eq!(embedded.detector.detector_count, 18);
    assert_eq!(
        embedded.normalize_detector("wfi04").as_deref(),
        Some("WFI04")
    );
    assert_eq!(embedded.normalize_detector("WFI19"), None);
    assert_eq!(embedded.normalize_filter("f146").as_deref(), Some("F146"));
    assert_eq!(embedded.normalize_filter("F999"), None);
    assert!((embedded.computed_pixel_area_sr() - 2.84e-13).abs() < 5e-15);
}

#[test]
fn custom_non_roman_telescope_profile_loads_and_invalid_profiles_fail_closed() {
    // Demonstrate multi-mission adaptability with a Vera Rubin LSST profile
    let rubin_json = r#"{
      "schemaVersion": 1,
      "id": "rubin-lsst",
      "name": "Vera C. Rubin Observatory — LSSTCam",
      "archiveFormat": "fits",
      "defaultS3BaseUrl": "https://example.org/lsst/",
      "detector": {
        "widthPx": 4072,
        "heightPx": 4000,
        "centerX": 2036.0,
        "centerY": 2000.0,
        "pixelScaleArcsec": 0.20,
        "defaultPixelAreaSr": 9.40e-13,
        "detectorPrefix": "S",
        "detectorCount": 2,
        "detectors": ["R22_S11", "R22_S12"]
      },
      "photometry": {
        "apertureRadiiPx": { "core": 2.0, "nominal": 3.5, "wide": 5.0 },
        "minSysFloorFrac": 0.005,
        "saturatedCoreMinAreaPx": 180,
        "dqSaturatedBit": 1,
        "centroidPassMaxPx": 0.30,
        "centroidWarnMaxPx": 0.60,
        "empiricalNoiseMinBinStars": 25
      },
      "filters": {
        "defaultSurveyFilter": "r",
        "supported": ["u", "g", "r", "i", "z", "y"],
        "rgbDefault": { "blue": "g", "green": "r", "red": "i" }
      },
      "astrometry": {
        "mpcObservatoryCode": "X05",
        "horizonsNaifId": "X05",
        "observerRegime": "ground",
        "geocentricMinKm": 0.0,
        "geocentricMaxKm": 10000.0,
        "catalogMatchRadiusArcsec": 0.50
      }
    }"#;
    let rubin = InstrumentProfile::from_json_str(rubin_json).expect("Rubin profile must validate");
    assert_eq!(rubin.id, "rubin-lsst");
    assert_eq!(rubin.archive_format, "fits");
    assert_eq!(rubin.normalize_filter("R").as_deref(), Some("r"));
    assert_ne!(rubin.digest(), InstrumentProfile::roman_wfi().digest());

    // Fail closed on inverted aperture radii (`core >= nominal`)
    let bad_ap = rubin_json.replace(
        r#""core": 2.0, "nominal": 3.5"#,
        r#""core": 4.0, "nominal": 3.5"#,
    );
    assert!(InstrumentProfile::from_json_str(&bad_ap).is_err());

    // Fail closed on unsupported archiveFormat
    let bad_fmt = rubin_json.replace(r#""archiveFormat": "fits""#, r#""archiveFormat": "png""#);
    assert!(InstrumentProfile::from_json_str(&bad_fmt).is_err());
}
