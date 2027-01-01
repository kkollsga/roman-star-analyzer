use roman_star_analyzer::registry::{
    angular_sep_arcsec, classify_host_star, classify_novelty, compute_sky_coords_3d,
    format_candidate_id, format_sexagesimal_j2000, is_vizier_backend_error, parse_coordinate_query,
    parse_gaia_tap_json, parse_vizier_2mass_tsv, parse_vizier_gaia_tsv, parse_vizier_vsx_tsv,
    write_registry_csv, CandidateRegistry, CandidateRegistryEntry, GaiaMatch, VsxMatch,
};

#[test]
fn parses_gaia_dr3_tap_json_with_populated_and_null_fields() {
    let payload = br#"{
        "metadata": [
            {"name": "source_id"},
            {"name": "ra"},
            {"name": "dec"},
            {"name": "phot_g_mean_mag"},
            {"name": "bp_rp"},
            {"name": "parallax"},
            {"name": "parallax_error"},
            {"name": "teff_gspphot"},
            {"name": "logg_gspphot"},
            {"name": "distance_gspphot"},
            {"name": "phot_variable_flag"}
        ],
        "data": [
            [4657988205468741632, 79.892341, -69.123456, 17.5512, -0.0064, 0.0412, 0.0891, 9850.44, 4.2134, 49812.34, "VARIABLE"],
            ["4056614654344132096", 268.52298, -28.77718, 20.114, null, null, null, null, null, null, "NOT_AVAILABLE"]
        ]
    }"#;

    let rows = parse_gaia_tap_json(payload).expect("Gaia JSON should parse");
    assert_eq!(rows.len(), 2);

    assert_eq!(rows[0].source_id, "4657988205468741632");
    assert!((rows[0].ra_deg - 79.892341).abs() < 1e-9);
    assert_eq!(rows[0].g_mag, Some(17.551));
    assert_eq!(rows[0].bp_rp, Some(-0.006));
    assert_eq!(rows[0].teff_k, Some(9850.4));
    assert_eq!(rows[0].logg, Some(4.213));
    assert_eq!(rows[0].distance_pc, Some(49812.3));
    assert_eq!(rows[0].phot_variable_flag.as_deref(), Some("VARIABLE"));

    assert_eq!(rows[1].source_id, "4056614654344132096");
    assert_eq!(rows[1].g_mag, Some(20.114));
    assert_eq!(rows[1].bp_rp, None);
    assert_eq!(rows[1].teff_k, None);
    assert_eq!(rows[1].logg, None);
    assert_eq!(rows[1].phot_variable_flag.as_deref(), Some("NOT_AVAILABLE"));
}

#[test]
fn parses_vizier_vsx_tsv_match_and_empty_document_ref() {
    let real_tsv = "\
#Title: AAVSO International Variable Star Index VSX (Watson+, 2006-)
#Table: B/vsx/vsx
Name\tType\tPeriod\tmax\tmin\t_r
\t\td\tmag\tmag\tarcsec
----------------------\t----\t----------\t------\t------\t------
OGLE-BLG-ECL-168808   \tE   \t  0.598067\t18.210\t19.040\t 0.331
";
    let m = parse_vizier_vsx_tsv(real_tsv).expect("should parse VSX row");
    assert_eq!(m.name, "OGLE-BLG-ECL-168808");
    assert_eq!(m.var_type, "E");
    assert_eq!(m.period_days, Some(0.598067));
    assert_eq!(m.max_mag.as_deref(), Some("18.210"));
    assert_eq!(m.min_mag.as_deref(), Some("19.040"));
    assert_eq!(m.sep_arcsec, 0.331);

    // VizieR returns a DocumentRef footer when zero stars match inside the cone.
    let empty_tsv = "\
#Title: AAVSO International Variable Star Index VSX
#INFO -c=268.522980 -28.777180, rm=2.50 arcsec
DocumentRef: VOTx1234567890
";
    assert!(parse_vizier_vsx_tsv(empty_tsv).is_none());

    // Multi-row unsorted response picks the closest match by _r.
    let multi_tsv = "\
Name\tType\tPeriod\tmax\tmin\t_r
\t\td\tmag\tmag\tarcsec
---\t---\t---\t---\t---\t---
FAR-STAR\tE\t1.2\t19.0\t20.0\t1.90
CLOSE-STAR\tRRAB\t0.55\t18.1\t18.9\t0.07
";
    let closest = parse_vizier_vsx_tsv(multi_tsv).expect("should pick closest VSX match");
    assert_eq!(closest.name, "CLOSE-STAR");
    assert_eq!(closest.sep_arcsec, 0.07);

    // Backend STDB_ERR or empty #RESOURCE= banner must be flagged as an error, never treated as "no star found".
    let stdb_err = "#   VizieR Astronomical Server\n# -- no connection\n# Report from: stdb_conn_dbms, Status: STDB_ERR\n";
    let empty_res = "#   VizieR Astronomical Server\n#RESOURCE=\n#Name:\n";
    assert!(is_vizier_backend_error(stdb_err));
    assert!(is_vizier_backend_error(empty_res));
    assert!(!is_vizier_backend_error(empty_tsv));
}

#[test]
fn parses_vizier_gaia_dr3_tsv_fallback() {
    let tsv = "\
#Title: Gaia DR3 Part 1. Main source (Gaia Collaboration, 2022)
Source\tRA_ICRS\tDE_ICRS\tGmag\tBP-RP\tPlx\te_Plx\tTeff\tlogg\tDist\tVarFlag\t_r
 \tdeg\tdeg\tmag\tmag\tmas\tmas\tK\t[cm/s2]\tpc\t \tarcsec
-------------------\t---------------\t---------------\t---------\t---------\t---------\t-------\t-------\t-------\t----------\t-------------\t-----
4657986835382969728\t080.50805256589\t-69.54157215491\t19.913730\t         \t         \t       \t       \t       \t          \tNOT_AVAILABLE\t1.034
4657986835433208192\t080.50770811444\t-69.54184853071\t17.549067\t-0.005835\t   0.1075\t 0.1135\t 9850.4\t 4.2130\t 49812.3  \tVARIABLE     \t0.056
";
    let rows = parse_vizier_gaia_tsv(tsv);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].source_id, "4657986835382969728");
    assert_eq!(rows[0].bp_rp, None);
    assert_eq!(rows[1].source_id, "4657986835433208192");
    assert_eq!(rows[1].g_mag, Some(17.549));
    assert_eq!(rows[1].bp_rp, Some(-0.006));
    assert_eq!(rows[1].teff_k, Some(9850.4));
    assert_eq!(rows[1].logg, Some(4.213));
    assert_eq!(rows[1].distance_pc, Some(49812.3));
    assert_eq!(rows[1].phot_variable_flag.as_deref(), Some("VARIABLE"));
}

#[test]
fn formats_j2000_sexagesimal_and_angular_separation() {
    let s = format_sexagesimal_j2000(268.52298, -28.77718);
    assert_eq!(s, "17h54m05.52s -28d46m37.8s");

    let north = format_sexagesimal_j2000(15.0, 45.5);
    assert_eq!(north, "01h00m00.00s +45d30m00.0s");

    // 1 arcsec offset in declination
    let sep_dec = angular_sep_arcsec(268.5, -28.0, 268.5, -28.0 + 1.0 / 3600.0);
    assert!((sep_dec - 1.0).abs() < 1e-4);

    // RA wraparound across 0/360 deg at Dec = 0
    let sep_wrap = angular_sep_arcsec(359.9997222222, 0.0, 0.0002777778, 0.0);
    assert!((sep_wrap - 2.0).abs() < 1e-3);
}

#[test]
fn classifies_host_stars_and_novelty() {
    let dwarf = GaiaMatch {
        source_id: "1".into(),
        sep_arcsec: 0.05,
        ra_deg: 0.0,
        dec_deg: 0.0,
        pmra_mas_yr: None,
        pmdec_mas_yr: None,
        g_mag: Some(18.0),
        bp_rp: Some(1.1),
        parallax_mas: Some(1.0),
        parallax_err_mas: Some(0.1),
        teff_k: Some(5200.0),
        logg: Some(4.45),
        distance_pc: Some(1000.0),
        phot_variable_flag: Some("NOT_AVAILABLE".into()),
    };
    let giant = GaiaMatch {
        logg: Some(2.6),
        ..dwarf.clone()
    };
    let neighbor = GaiaMatch {
        sep_arcsec: 1.11,
        ..dwarf.clone()
    };
    let gaia_var = GaiaMatch {
        phot_variable_flag: Some("VARIABLE".into()),
        ..dwarf.clone()
    };
    let vsx_hit = VsxMatch {
        name: "OGLE-BLG-ECL-168808".into(),
        var_type: "E".into(),
        period_days: Some(0.598),
        max_mag: None,
        min_mag: None,
        sep_arcsec: 0.33,
    };

    assert_eq!(classify_host_star(None), "optical_dropout_ir_only");
    assert_eq!(
        classify_host_star(Some(&neighbor)),
        "optical_dropout_nearby_gaia_neighbor"
    );
    assert_eq!(classify_host_star(Some(&dwarf)), "main_sequence_dwarf");
    assert_eq!(classify_host_star(Some(&giant)), "giant_or_supergiant");

    assert_eq!(
        classify_novelty("PASS", Some(&dwarf), Some(&vsx_hit)),
        "KNOWN_VARIABLE"
    );
    assert_eq!(
        classify_novelty("PASS", Some(&gaia_var), None),
        "KNOWN_VARIABLE"
    );
    assert_eq!(
        classify_novelty("PASS", Some(&dwarf), None),
        "NOVEL_CANDIDATE"
    );
    assert_eq!(
        classify_novelty("CHECK_CENTROID", Some(&dwarf), None),
        "NEEDS_FOLLOWUP"
    );
}

#[test]
fn writes_valid_registry_csv() {
    let dir = std::env::temp_dir().join("roman_registry_csv_test");
    let _ = std::fs::create_dir_all(&dir);
    let csv_path = dir.join("registry.csv");

    let reg = CandidateRegistry {
        schema_version: 1,
        archive_dir: "/tmp/test_arc".into(),
        catalog_digest: "abc123".into(),
        snapshot_digest: "def456".into(),
        filter: Some("F146".into()),
        detector: Some("WFI01".into()),
        search_radius_arcsec: 2.0,
        gaia_provider: "esa_gaia_tap".into(),
        gaia_checked: true,
        vsx_checked: true,
        nasa_exoplanet_checked: true,
        total_checked: 1,
        gaia_matched: 1,
        confirmed_exoplanets: 0,
        known_variables: 0,
        novel_candidates: 1,
        catalog_errors: 0,
        entries: vec![CandidateRegistryEntry {
            star_id: 4070,
            candidate_id: format_candidate_id(79.892341, -69.123456),
            j2000_coord: "05h19m34.16s -69d07m24.4s".into(),
            ra_deg: 79.892341,
            dec_deg: -69.123456,
            coords_3d: Some(compute_sky_coords_3d(79.892341, -69.123456, None)),
            classification: "VARIABLE".into(),
            vetting_status: "PASS".into(),
            novelty_status: "NOVEL_CANDIDATE".into(),
            host_classification: "hot_blue_star".into(),
            median_ab_mag: 17.85,
            amplitude_mag: 0.24,
            von_neumann_eta: 0.42,
            event_centroid_shift_px: 0.05,
            bls_depth_pct: Some(2.4),
            bls_snr: Some(8.7),
            gaia_dr3: Some(GaiaMatch {
                source_id: "4657986835433208192".into(),
                sep_arcsec: 0.02,
                ra_deg: 79.89234,
                dec_deg: -69.12345,
                pmra_mas_yr: None,
                pmdec_mas_yr: None,
                g_mag: Some(17.55),
                bp_rp: Some(-0.006),
                parallax_mas: None,
                parallax_err_mas: None,
                teff_k: None,
                logg: None,
                distance_pc: None,
                phot_variable_flag: Some("NOT_AVAILABLE".into()),
            }),
            two_mass: None,
            vsx: None,
            confirmed_exoplanet: None,
        }],
    };

    write_registry_csv(&csv_path, &reg).expect("CSV write should succeed");
    let text = std::fs::read_to_string(&csv_path).expect("CSV should be readable");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].starts_with("star_id,candidate_id,j2000,ra_deg,dec_deg,"));
    assert!(lines[1].contains("4657986835433208192"));
    assert!(lines[1].contains("RSA J051934.16-690724.4"));
    assert!(lines[1].contains("NOVEL_CANDIDATE"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn parses_candidate_ids_and_2mass_and_computes_exact_galactic_3d_coords() {
    // Round-trip RSA candidate ID and 2MASS J-designation
    let cid = format_candidate_id(80.507708, -69.541833);
    assert_eq!(cid, "RSA J052201.85-693230.6");
    let (ra, dec) = parse_coordinate_query(&cid).expect("RSA ID should parse");
    assert!(angular_sep_arcsec(ra, dec, 80.507708, -69.541833) < 0.15);

    let (ra_tm, dec_tm) =
        parse_coordinate_query("2MASS J17541796-2841124").expect("2MASS J ID should parse");
    assert!((ra_tm - 268.574833).abs() < 1e-3);
    assert!((dec_tm - (-28.686778)).abs() < 1e-3);

    // Galactic Center (Sgr A*): RA = 266.4168 deg, Dec = -29.0078 deg -> l ≈ 359.94 deg, b ≈ -0.05 deg
    let gc = compute_sky_coords_3d(266.4168, -29.0078, None);
    let dl = (gc.galactic_l_deg + 180.0).rem_euclid(360.0) - 180.0;
    assert!(
        dl.abs() < 0.15,
        "GC l should be near 0, got {}",
        gc.galactic_l_deg
    );
    assert!(
        gc.galactic_b_deg.abs() < 0.15,
        "GC b should be near 0, got {}",
        gc.galactic_b_deg
    );
    assert!(gc.heliocentric_xyz_pc.is_none());

    // North Galactic Pole: RA = 192.85948 deg, Dec = +27.12825 deg -> b ≈ +90.0 deg
    let ngp = compute_sky_coords_3d(192.85948, 27.12825, None);
    assert!((ngp.galactic_b_deg - 90.0).abs() < 0.01);

    // High-SNR Gaia parallax -> exact 3D Heliocentric & Galactocentric Cartesian coords
    let nearby = GaiaMatch {
        source_id: "999".into(),
        sep_arcsec: 0.04,
        ra_deg: 266.4168,
        dec_deg: -29.0078,
        pmra_mas_yr: None,
        pmdec_mas_yr: None,
        g_mag: Some(12.0),
        bp_rp: Some(1.0),
        parallax_mas: Some(1.0), // 1000 pc toward Galactic Center
        parallax_err_mas: Some(0.05),
        teff_k: Some(5500.0),
        logg: Some(4.4),
        distance_pc: Some(980.0),
        phot_variable_flag: None,
    };
    let c3 = compute_sky_coords_3d(266.4168, -29.0078, Some(&nearby));
    assert_eq!(c3.distance_source, "gaia_parallax");
    assert_eq!(c3.distance_pc, Some(1000.0));
    let hxyz = c3.heliocentric_xyz_pc.expect("should have 3D xyz");
    assert!((hxyz[0] - 1000.0).abs() < 5.0);
    let gxyz = c3
        .galactocentric_xyz_pc
        .expect("should have galactocentric xyz");
    assert!((gxyz[0] - (-7178.0)).abs() < 5.0);

    // 2MASS VizieR TSV parser
    let tsv = "\
#Title: 2MASS All-Sky Catalog
2MASS\tRAJ2000\tDEJ2000\tJmag\tHmag\tKmag\t_r
\tdeg\tdeg\tmag\tmag\tmag\tarcsec
---\t---\t---\t---\t---\t---\t---
17541796-2841124\t268.574833\t-28.686778\t15.231\t14.112\t13.654\t0.142
";
    let tm = parse_vizier_2mass_tsv(tsv).expect("should parse 2MASS TSV");
    assert_eq!(tm.designation, "2MASS J17541796-2841124");
    assert_eq!(tm.k_mag, Some(13.654));
    assert_eq!(tm.sep_arcsec, 0.142);
}

#[test]
fn nasa_exoplanet_archive_json_and_win_promotion() {
    use roman_star_analyzer::registry::{
        classify_novelty_with_exoplanet, parse_nasa_exoplanet_json,
    };
    let sample = br#"[
        {
            "pl_name": "OGLE-2016-BLG-1195L b",
            "hostname": "OGLE-2016-BLG-1195L",
            "ra": 268.8492,
            "dec": -30.2064,
            "discoverymethod": "Microlensing",
            "disc_year": 2017,
            "pl_orbper": null,
            "pl_rade": 1.12,
            "pl_bmasse": 1.43,
            "sy_dist": 3910.0
        }
    ]"#;
    let parsed = parse_nasa_exoplanet_json(sample).expect("parse NASA TAP JSON");
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].name, "OGLE-2016-BLG-1195L b");
    assert_eq!(parsed[0].discovery_method.as_deref(), Some("Microlensing"));
    assert_eq!(parsed[0].discovery_year, Some(2017));
    assert_eq!(
        classify_novelty_with_exoplanet("PASS", None, None, Some(&parsed[0])),
        "KNOWN_PLANET_HOST_NEARBY"
    );

    // Also verify Gaia DR3 J2016.0 -> Roman 2026.75 proper motion propagation (~10.75 yr)!
    use roman_star_analyzer::registry::propagate_gaia_position;
    let moving = GaiaMatch {
        source_id: "123".into(),
        sep_arcsec: 0.0,
        ra_deg: 268.5,
        dec_deg: -28.7,
        pmra_mas_yr: Some(0.0),
        pmdec_mas_yr: Some(50.0),
        g_mag: Some(17.0),
        bp_rp: None,
        parallax_mas: None,
        parallax_err_mas: None,
        teff_k: None,
        logg: None,
        distance_pc: None,
        phot_variable_flag: None,
    };
    let (_ra_p, dec_p) = propagate_gaia_position(&moving, 2026.75);
    let shift_arcsec = (dec_p - moving.dec_deg) * 3600.0;
    assert!(
        (shift_arcsec - 0.5375).abs() < 1e-3,
        "Expected 0.5375\" shift for 50 mas/yr over 10.75 yr, got {shift_arcsec}\""
    );

    // Verify 14-column VizieR Gaia DR3 TSV parses pmRA & pmDE cleanly!
    let vizier_pm = "\
# VizieR
Source\tRA_ICRS\tDE_ICRS\tpmRA\tpmDE\tGmag\tBP-RP\tPlx\te_Plx\tTeff\tlogg\tDist\tVarFlag\t_r
------\t-------\t-------\t----\t----\t----\t-----\t---\t-----\t----\t----\t----\t-------\t--
4062441234567890123\t268.500000\t-28.700000\t-12.500\t24.000\t16.40\t1.35\t0.42\t0.05\t5400\t4.3\t2200\tNOT_AVAILABLE\t0.04
";
    let vrows = parse_vizier_gaia_tsv(vizier_pm);
    assert_eq!(vrows.len(), 1);
    assert_eq!(vrows[0].pmra_mas_yr, Some(-12.5));
    assert_eq!(vrows[0].pmdec_mas_yr, Some(24.0));

    // Verify 13-column VizieR exact-ID response (with pmRA/pmDE and NO `_r` column)!
    let vizier_exact_id = "\
# VizieR exact Source= lookup
Source\tRA_ICRS\tDE_ICRS\tpmRA\tpmDE\tGmag\tBP-RP\tPlx\te_Plx\tTeff\tlogg\tDist\tVarFlag
------\t-------\t-------\t----\t----\t----\t-----\t---\t-----\t----\t----\t----\t-------
4657988205468741632\t80.507708\t-69.541833\t1.850\t0.240\t17.12\t0.15\t0.02\t0.08\t9800\t4.1\t49000\tVARIABLE
";
    let exact_rows = parse_vizier_gaia_tsv(vizier_exact_id);
    assert_eq!(
        exact_rows.len(),
        1,
        "13-column VizieR exact-ID TSV without _r must parse"
    );
    assert_eq!(exact_rows[0].source_id, "4657988205468741632");
    assert_eq!(exact_rows[0].sep_arcsec, 0.0);
    assert_eq!(exact_rows[0].pmra_mas_yr, Some(1.85));
    assert_eq!(exact_rows[0].pmdec_mas_yr, Some(0.24));
}

#[test]
fn persistent_catalog_cache_roundtrip_radius_epoch_and_lazy_merge() {
    use roman_star_analyzer::registry::{
        is_vizier_backend_error, CandidateRegistry, CandidateRegistryEntry, CatalogLookupCache,
        GaiaMatch, VsxMatch,
    };

    let tmp_dir = std::env::temp_dir().join(format!("roman_cat_cache_dir_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let tmp_path = tmp_dir.join("catalog_cache.json");

    let mut cache = CatalogLookupCache::load_or_empty(&tmp_path);
    assert!(cache.lookup_gaia(80.80, -69.40, 2.0, 2026.9).is_none());

    // 1. Exact coordinate/epoch/radius matching & separation recomputation (Astra P0 #2)
    //    Store a Gaia variable 0.56" away at epoch 2026.9 in a 2.0" search cone.
    let g_hit = GaiaMatch {
        source_id: "4657988205468741632".into(),
        sep_arcsec: 0.56,
        ra_deg: 80.80,
        dec_deg: -69.40 + 0.56 / 3600.0,
        pmra_mas_yr: Some(0.0),
        pmdec_mas_yr: Some(0.0),
        g_mag: Some(17.2),
        bp_rp: Some(0.8),
        parallax_mas: None,
        parallax_err_mas: None,
        teff_k: None,
        logg: None,
        distance_pc: None,
        phot_variable_flag: Some("VARIABLE".into()),
    };
    cache.record_gaia(80.80, -69.40, 2.0, 2026.9, Some(g_hit.clone()));

    // Exact same star at 2.0" hits and returns recomputed ~0.56" match
    let hit = cache
        .lookup_gaia(80.80, -69.40, 2.0, 2026.9)
        .expect("exact match cache hit")
        .expect("Gaia match present");
    assert!((hit.sep_arcsec - 0.56).abs() < 0.01);

    // Narrower 0.20" query MUST NOT return the 0.56" match (returns Some(None) since closest in 2.0" is 0.56")
    assert!(matches!(
        cache.lookup_gaia(80.80, -69.40, 0.20, 2026.9),
        Some(None)
    ));
    // Neighboring target 0.12" away MUST miss cache completely (prevents cross-star aliasing!)
    assert!(cache
        .lookup_gaia(80.80, -69.40 + 0.12 / 3600.0, 2.0, 2026.9)
        .is_none());
    // 6-month epoch change MUST miss cache (prevents stale proper-motion separation!)
    assert!(cache.lookup_gaia(80.80, -69.40, 2.0, 2027.4).is_none());
    // Larger requested radius (2.5" > cached 2.0") MUST miss cache!
    assert!(cache.lookup_gaia(80.80, -69.40, 2.5, 2026.9).is_none());

    // 2. Lazy merge & read-merge-write concurrency (Astra P2)
    cache.record_vsx(
        80.80,
        -69.40,
        2.5,
        Some(VsxMatch {
            name: "OGLE-LMC-RRLYR-00001".into(),
            var_type: "RRAB".into(),
            period_days: Some(0.55),
            max_mag: Some("18.9".into()),
            min_mag: Some("19.7".into()),
            sep_arcsec: 0.08,
        }),
    );
    cache.save_atomic(&tmp_path).expect("save atomic cache");

    // Independent second process saves a second star without having loaded the first -> merge must preserve BOTH!
    let mut cache2 = CatalogLookupCache::default();
    cache2.record_gaia(81.00, -69.50, 2.0, 2026.9, None);
    cache2
        .save_atomic(&tmp_path)
        .expect("concurrent merge save");

    let reloaded = CatalogLookupCache::load_or_empty(&tmp_path);
    assert!(reloaded
        .lookup_gaia(80.80, -69.40, 2.0, 2026.9)
        .and_then(|o| o)
        .is_some());
    assert!(matches!(
        reloaded.lookup_gaia(81.00, -69.50, 2.0, 2026.9),
        Some(None)
    ));
    let vsx = reloaded
        .lookup_vsx(80.80, -69.40, 2.5)
        .expect("VSX cache hit")
        .expect("VSX match present");
    assert_eq!(vsx.name, "OGLE-LMC-RRLYR-00001");

    // 3. Tampered cache JSON (deleting Gaia match without updating recordsSha256) MUST be rejected!
    let raw_json = std::fs::read_to_string(&tmp_path).unwrap();
    let tampered = raw_json.replace("4657988205468741632", "0000000000000000000");
    std::fs::write(&tmp_path, tampered).unwrap();
    let rejected = CatalogLookupCache::load_or_empty(&tmp_path);
    assert!(
        rejected.records.is_empty(),
        "Tampered catalog cache with mismatched recordsSha256 must be discarded"
    );

    // 4. Malformed VizieR response containing `#Table` AND `#ERROR` MUST be flagged as backend error (Astra P1 #3)
    assert!(is_vizier_backend_error(
        "#Table B/vsx/vsx\n#ERROR: database unavailable\n"
    ));

    // 5. Legacy skipped / stale / contradictory registry MUST NOT seed cache (Astra P0 #1)
    let mut seed_cache = CatalogLookupCache::default();
    let skipped_reg = CandidateRegistry {
        schema_version: 2,
        archive_dir: "x".into(),
        catalog_digest: "cat_ok".into(),
        snapshot_digest: "snap_ok".into(),
        filter: None,
        detector: None,
        search_radius_arcsec: 2.0,
        gaia_provider: "skipped".into(),
        gaia_checked: false,
        vsx_checked: true,
        nasa_exoplanet_checked: false,
        total_checked: 1,
        gaia_matched: 0,
        confirmed_exoplanets: 0,
        known_variables: 0,
        novel_candidates: 0,
        catalog_errors: 0,
        entries: vec![CandidateRegistryEntry {
            star_id: 1,
            candidate_id: "RSA J052312.00-692400.0".into(),
            j2000_coord: "05:23:12.00 -69:24:00.0".into(),
            ra_deg: 80.80,
            dec_deg: -69.40,
            coords_3d: None,
            classification: "transit_candidate".into(),
            vetting_status: "PASS".into(),
            novelty_status: "UNVERIFIED_CATALOG_SKIPPED".into(),
            host_classification: "optical_dropout_ir_only".into(),
            median_ab_mag: 20.0,
            amplitude_mag: 0.05,
            von_neumann_eta: 0.5,
            event_centroid_shift_px: 0.02,
            bls_depth_pct: None,
            bls_snr: None,
            gaia_dr3: None,
            two_mass: None,
            vsx: None,
            confirmed_exoplanet: None,
        }],
    };
    seed_cache.seed_from_registry(&skipped_reg, "cat_ok", "snap_ok", 2026.9);
    assert!(
        seed_cache.lookup_gaia(80.80, -69.40, 2.0, 2026.9).is_none(),
        "Legacy skipped Gaia entry must NEVER become a verified cached miss"
    );
    assert!(
        seed_cache.lookup_vsx(80.80, -69.40, 2.5).is_none(),
        "UNVERIFIED_CATALOG_SKIPPED entry must NEVER seed VSX cache"
    );

    // 6. Exact center isolation (Astra P0 #2): a 1 mas shifted query MUST NOT overwrite the
    //    original center's cached match!
    let mut shift_cache = CatalogLookupCache::default();
    let g_close = GaiaMatch {
        sep_arcsec: 0.20,
        dec_deg: -69.40 + 0.1995 / 3600.0,
        ..g_hit.clone()
    };
    shift_cache.record_gaia(80.80, -69.40, 0.20, 2026.9, Some(g_close));
    // Recording a miss at a 1 mas shifted center creates a separate entry, leaving (80.80, -69.40) intact!
    shift_cache.record_gaia(80.80, -69.40 - 0.001 / 3600.0, 0.20, 2026.9, None);
    assert!(
        shift_cache
            .lookup_gaia(80.80, -69.40, 0.20, 2026.9)
            .and_then(|o| o)
            .is_some(),
        "1 mas shifted query must NEVER overwrite original center's cached Gaia match"
    );

    // 7. Tampered registry with `gaiaDr3` removed while `gaiaMatched=1` MUST be rejected (Astra P0 #1)
    let mut tampered_reg = skipped_reg.clone();
    tampered_reg.gaia_provider = "esa_gaia_tap".into();
    tampered_reg.gaia_checked = true;
    tampered_reg.gaia_matched = 1;
    tampered_reg.entries[0].novelty_status = "KNOWN_VARIABLE".into();
    tampered_reg.known_variables = 1;
    seed_cache.seed_from_registry(&tampered_reg, "cat_ok", "snap_ok", 2026.9);
    assert!(
        seed_cache.lookup_gaia(80.80, -69.40, 2.0, 2026.9).is_none(),
        "Inconsistent registry with missing gaiaDr3 vs gaiaMatched=1 must NEVER seed cache"
    );

    // 8. Concurrent locked saves from 2 threads writing 15 distinct records each MUST preserve all 30! (Astra P2)
    let conc_path = tmp_dir.join("concurrent_cache.json");
    let p_a = conc_path.clone();
    let p_b = conc_path.clone();
    let t_a = std::thread::spawn(move || {
        let mut c = CatalogLookupCache::default();
        for i in 0..15 {
            c.record_gaia(80.0 + i as f64 * 0.01, -69.0, 2.0, 2026.9, None);
        }
        c.save_atomic(&p_a).expect("thread A save");
    });
    let t_b = std::thread::spawn(move || {
        let mut c = CatalogLookupCache::default();
        for i in 0..15 {
            c.record_gaia(81.0 + i as f64 * 0.01, -69.0, 2.0, 2026.9, None);
        }
        c.save_atomic(&p_b).expect("thread B save");
    });
    t_a.join().unwrap();
    t_b.join().unwrap();
    let conc_loaded = CatalogLookupCache::load_or_empty(&conc_path);
    assert_eq!(
        conc_loaded.records.len(),
        30,
        "Locked concurrent read-merge-write saves must retain all 30 distinct records"
    );
    assert_eq!(conc_loaded.schema_version, 3);

    // 8b. Legacy v2 cache file with matching SHA-256 MUST be rejected on upgrade to v3!
    let mut legacy_v2 = conc_loaded.clone();
    legacy_v2.schema_version = 2;
    let legacy_v2_path = tmp_dir.join("legacy_v2_cache.json");
    std::fs::write(&legacy_v2_path, serde_json::to_vec(&legacy_v2).unwrap()).unwrap();
    let v2_rejected = CatalogLookupCache::load_or_empty(&legacy_v2_path);
    assert!(
        v2_rejected.records.is_empty(),
        "Legacy v2 cache must be rejected on upgrade to v3"
    );
    assert_eq!(v2_rejected.schema_version, 3);

    // 9. Symlinked cache destination MUST be rejected with PermissionDenied (Astra P1 #4)
    #[cfg(unix)]
    {
        let victim = tmp_dir.join("victim.txt");
        std::fs::write(&victim, "keep-me").unwrap();
        let sym = tmp_dir.join("symlink_cache.json");
        std::os::unix::fs::symlink(&victim, &sym).unwrap();
        let err = cache2
            .save_atomic(&sym)
            .expect_err("symlinked cache destination must be rejected");
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep-me");
    }

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn jpl_sbident_sexagesimal_formatting_ra_wrap_and_error_propagation() {
    use roman_star_analyzer::registry::{
        build_jpl_sbident_query_params, parse_jpl_sbident_response,
    };

    let l2_pos = [1_500_000.0, -240_000.0, 85_000.0];
    let l2_vel = Some([0.25, -0.18, 0.04]);

    // 1. Southern Galactic Bulge coordinates: verified L2 xobs, whole-second obs-time (fractional
    //    seconds rounded), hyphen-delimited sexagesimal + M-prefix negative Dec.
    let params = build_jpl_sbident_query_params(
        266.4000,
        -29.0000,
        "2026-09-29T12:30:00.744Z",
        2.0,
        l2_pos,
        l2_vel,
    )
    .unwrap();
    let map: std::collections::HashMap<_, _> = params.into_iter().collect();
    assert!(
        !map.contains_key("mpc-code"),
        "Must use xobs state vector instead of unsupported mpc-code=289"
    );
    assert_eq!(
        map.get("xobs").map(String::as_str),
        Some("1500000.000,-240000.000,85000.000,0.250000,-0.180000,0.040000")
    );
    assert_eq!(
        map.get("obs-time").map(String::as_str),
        Some("2026-09-29_12:30:01")
    );
    assert_eq!(
        map.get("fov-ra-center").map(String::as_str),
        Some("17-45-36.00")
    );
    assert_eq!(
        map.get("fov-dec-center").map(String::as_str),
        Some("M29-00-00.0")
    );
    let ra_hw: f64 = map["fov-ra-hwidth"].parse().unwrap();
    let dec_hw: f64 = map["fov-dec-hwidth"].parse().unwrap();
    assert!(ra_hw > dec_hw, "RA half-width must account for 1/cos(dec)");

    // 2. Positive declination (no M prefix), position-only xobs, and RA wrap seam near 360 deg
    let params_pos = build_jpl_sbident_query_params(
        359.99999,
        12.5,
        "2026-10-01T00:00:00.123Z",
        2.0,
        l2_pos,
        None,
    )
    .unwrap();
    let map_pos: std::collections::HashMap<_, _> = params_pos.into_iter().collect();
    assert_eq!(
        map_pos.get("xobs").map(String::as_str),
        Some("1500000.000,-240000.000,85000.000")
    );
    assert_eq!(
        map_pos.get("obs-time").map(String::as_str),
        Some("2026-10-01_00:00:00")
    );
    assert_eq!(
        map_pos.get("fov-ra-center").map(String::as_str),
        Some("00-00-00.00")
    );
    assert_eq!(
        map_pos.get("fov-dec-center").map(String::as_str),
        Some("12-30-00.0")
    );

    // 3. Invalid inputs fail closed (bad dec, empty/garbage timestamp, degenerate/NaN xobs)
    assert!(
        build_jpl_sbident_query_params(10.0, 95.0, "2026-10-01T00:00:00Z", 2.0, l2_pos, None)
            .is_err()
    );
    assert!(build_jpl_sbident_query_params(10.0, 10.0, "", 2.0, l2_pos, None).is_err());
    assert!(build_jpl_sbident_query_params(
        10.0,
        10.0,
        "2026-10-05T00:24:00:bogusZ",
        2.0,
        l2_pos,
        None
    )
    .is_err());
    assert!(build_jpl_sbident_query_params(
        10.0,
        10.0,
        "2026-10-01T00:00:00Z",
        2.0,
        [0.0, 0.0, 0.0],
        None
    )
    .is_err());
    assert!(build_jpl_sbident_query_params(
        10.0,
        10.0,
        "2026-10-01T00:00:00Z",
        2.0,
        [f64::NAN, 1.0, 1.0],
        None
    )
    .is_err());

    // 4. Error payload MUST return Err (never collapse to Ok(None)!)
    let err_json = br#"{"code":"400","message":"Observatory code 289 not in obscode file"}"#;
    let err = parse_jpl_sbident_response(err_json, 266.4, -29.0, 2.0)
        .expect_err("JPL API error payload must return Err");
    assert!(err.to_string().contains("400"));

    // 5. Malformed/incomplete payloads MUST fail closed as Err:
    //    - empty JSON object
    //    - declared n_first_pass > 0 with missing data array
    //    - declared n_first_pass > 0 with empty data_first_pass array (count mismatch!)
    //    - positive data row without fields_first definitions
    //    - rows with zero parseable coordinates
    //    - mixed valid out-of-field row + malformed row (must fail closed, never Ok(None)!)
    assert!(parse_jpl_sbident_response(b"{}", 266.4, -29.0, 2.0).is_err());
    assert!(
        parse_jpl_sbident_response(br#"{"n_first_pass":1}"#, 266.4, -29.0, 2.0).is_err(),
        "n_first_pass=1 without data_first_pass must fail closed"
    );
    assert!(
        parse_jpl_sbident_response(
            br#"{"n_first_pass":1,"data_first_pass":[]}"#,
            266.4,
            -29.0,
            2.0
        )
        .is_err(),
        "n_first_pass=1 with empty data_first_pass must fail closed"
    );
    assert!(
        parse_jpl_sbident_response(
            br#"{"n_first_pass":1,"data_first_pass":[["(433) Eros","17:45:36","-29 00'00\""]]}"#,
            266.4,
            -29.0,
            2.0
        )
        .is_err(),
        "Headerless rows without fields_first must fail closed"
    );
    assert!(
        parse_jpl_sbident_response(
            br#"{"fields_first":["Object name","Astrometric RA (hh:mm:ss)","Astrometric Dec (dd mm'ss\")"],"data_first_pass":[["BadObj","not-an-ra","not-a-dec"]]}"#,
            266.4,
            -29.0,
            2.0
        )
        .is_err(),
        "Non-empty rows with zero parseable coordinates must fail closed"
    );
    assert!(
        parse_jpl_sbident_response(
            br#"{"n_first_pass":2,"fields_first":["Object name","Astrometric RA (hh:mm:ss)","Astrometric Dec (dd mm'ss\")"],"data_first_pass":[["FarObj","01:00:00","+10 00'00\""],["BrokenObj","bad-ra","bad-dec"]]}"#,
            266.4,
            -29.0,
            2.0
        )
        .is_err(),
        "Mixed valid out-of-field row + malformed row must fail closed instead of returning Ok(None)"
    );

    // 5b. Non-geocentric / barycentric 1 AU observer vectors MUST be rejected for JPL xobs
    assert!(
        roman_star_analyzer::registry::validate_jpl_geocentric_ephemeris(
            Some("ICRS/BCRS"),
            [150_022_952.5, 0.0, 0.0]
        )
        .is_err(),
        "Barycentric ICRS/BCRS 1 AU vector must be rejected for JPL geocentric xobs"
    );
    assert!(
        roman_star_analyzer::registry::validate_jpl_geocentric_ephemeris(Some("ICRS/BCRS"), l2_pos)
            .is_err(),
        "Explicit BCRS frame must be rejected even at L2 distance"
    );
    assert!(
        roman_star_analyzer::registry::validate_jpl_geocentric_ephemeris(None, l2_pos).is_err(),
        "Missing ephemeris reference frame must fail closed"
    );
    assert!(
        build_jpl_sbident_query_params(
            266.4,
            -29.0,
            "2026-10-01T00:00:00Z",
            2.0,
            [150_022_952.5, 0.0, 0.0],
            None
        )
        .is_err(),
        "1 AU barycentric position must be rejected directly by build_jpl_sbident_query_params"
    );
    assert!(
        roman_star_analyzer::registry::validate_jpl_geocentric_ephemeris(Some("ICRS"), l2_pos)
            .is_err(),
        "Bare ICRS without explicit geocentric origin must fail closed for JPL xobs"
    );
    assert!(
        roman_star_analyzer::registry::validate_jpl_geocentric_ephemeris(Some("GCRS"), l2_pos)
            .is_ok()
    );

    // 6. Explicit zero-match response returns Ok(None)
    assert!(
        parse_jpl_sbident_response(br#"{"n_first_pass":0}"#, 266.4, -29.0, 2.0)
            .unwrap()
            .is_none()
    );
    assert!(parse_jpl_sbident_response(
        br#"{"n_first_pass":0,"data_first_pass":[]}"#,
        266.4,
        -29.0,
        2.0
    )
    .unwrap()
    .is_none());

    // 7. Recorded live NASA JPL `sb_ident.api` response fixture (exact `fields_first` schema,
    //    `dd mm'ss"` declination punctuation, `Visual magnitude (V)`, scientific-notation rates).
    let live_jpl_fixture = br#"{
        "n_first_pass": 3,
        "fields_first": [
            "Object name",
            "Astrometric RA (hh:mm:ss)",
            "Astrometric Dec (dd mm'ss\")",
            "Dist. from center RA (\")",
            "Dist. from center Dec (\")",
            "Dist. from center Norm (\")",
            "Visual magnitude (V)",
            "RA rate (\"/h)",
            "Dec rate (\"/h)",
            "Est. error RA (\")",
            "Est. error Dec (\")"
        ],
        "data_first_pass": [
            ["3056 INAG (1978 VD1)", "17:43:29", "-28 51'12\"", "-2.E3", "528.", "1744.", "17.4", "5.439E+01", "3.074E+00", "36.84", "36.84"],
            ["719 Albert (A911 TB)", "09:26:25", "+02 44'52\"", "0.", "0.", "0.", "18.2", "-1.200E+01", "1.600E+01", "5.00", "5.00"],
            ["894 Erda (A918 LA)", "09:18:54", "+01 30'04\"", "-7.E3", "-4.E3", "8110.", "14.8", "-2.678E+01", "1.311E+01", "9868.", "9868."]
        ]
    }"#;
    // Exact coordinates of 719 Albert: 09:26:25 = 141.6041667 deg, +02 44'52" = +2.7477778 deg
    let ra_albert = (9.0 + 26.0 / 60.0 + 25.0 / 3600.0) * 15.0;
    let dec_albert = 2.0 + 44.0 / 60.0 + 52.0 / 3600.0;
    let m_albert = parse_jpl_sbident_response(live_jpl_fixture, ra_albert, dec_albert, 2.0)
        .unwrap()
        .expect("Must parse genuine JPL +dd mm'ss\" declination match for 719 Albert");
    assert_eq!(m_albert.name, "719 Albert (A911 TB)");
    assert!(
        m_albert.sep_arcsec < 0.05,
        "Expected 0.0 arcsec match, got {}",
        m_albert.sep_arcsec
    );
    assert_eq!(m_albert.v_mag, Some(18.2));
    assert_eq!(m_albert.rate_arcsec_hr, Some(20.0));

    // Exact coordinates of southern Bulge match 3056 INAG: 17:43:29, -28 51'12"
    let ra_inag = (17.0 + 43.0 / 60.0 + 29.0 / 3600.0) * 15.0;
    let dec_inag = -(28.0 + 51.0 / 60.0 + 12.0 / 3600.0);
    let m_inag = parse_jpl_sbident_response(live_jpl_fixture, ra_inag, dec_inag, 2.0)
        .unwrap()
        .expect("Must parse southern JPL -dd mm'ss\" match for 3056 INAG");
    assert_eq!(m_inag.name, "3056 INAG (1978 VD1)");
    assert!(m_inag.sep_arcsec < 0.05);
    assert_eq!(m_inag.v_mag, Some(17.4));
    assert!(
        (m_inag.rate_arcsec_hr.unwrap() - 54.48).abs() < 0.05,
        "Expected ~54.48 \"/hr from scientific-notation JPL rates, got {:?}",
        m_inag.rate_arcsec_hr
    );
}
