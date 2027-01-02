use roman_star_analyzer::cloud::{
    estimate_cloud_workload, launch_gcp_cloud_run, load_cloud_work_plan, normalize_detector_filter,
    render_gcp_startup_script, resolve_preset_specs, validate_gcp_name, validate_gcs_uri,
    validate_safe_id, validate_stsci_exposure_url, CloudPlanOptions, CloudTarget, CloudWorkPlan,
    GcpLaunchOptions, CLOUD_PLAN_SCHEMA_VERSION,
};

fn base_plan_opts(preset: &str) -> CloudPlanOptions {
    CloudPlanOptions {
        preset: preset.to_string(),
        plan_id: None,
        contributor: "kkollsga".to_string(),
        aperture: "psf".to_string(),
        max_stars: 0,
        use_dumo: true,
        top_candidates: 0,
        chunk_size: 32,
        max_epochs: 0,
        detectors: vec![],
        link_visits: true,
        detrend: true,
        custom_s3_prefix: None,
        custom_program_id: None,
        custom_region_id: None,
        custom_filter: None,
    }
}

#[test]
fn cloud_presets_detector_filters_and_custom_future_releases() {
    // 1. lmc-wfi04-proof yields both Nov 17 + Nov 29 visits paired in visit_group `lmc_wfi04`
    let proof = resolve_preset_specs(&base_plan_opts("lmc-wfi04-proof")).unwrap();
    assert_eq!(proof.len(), 2);
    assert_eq!(proof[0].0.sector_id, "lmc_1018_nov17_wfi04");
    assert_eq!(proof[1].0.sector_id, "lmc_1018_wfi04");
    assert_eq!(proof[0].1, "lmc_wfi04");
    assert_eq!(proof[1].1, "lmc_wfi04");

    // 2. lmc-nov29-all18 yields 18 detectors; lmc-full-all18 yields 36 (18 Nov 17 + 18 Nov 29)
    let nov29 = resolve_preset_specs(&base_plan_opts("lmc-nov29-all18")).unwrap();
    assert_eq!(nov29.len(), 18);
    let full = resolve_preset_specs(&base_plan_opts("lmc-full-all18")).unwrap();
    assert_eq!(full.len(), 36);

    // 3. Detector subset filtering works cleanly across comma-separated / mixed-case inputs
    let mut sub = base_plan_opts("lmc-full-all18");
    sub.detectors = vec!["wfi04,WFI05".to_string()];
    let sub_specs = resolve_preset_specs(&sub).unwrap();
    assert_eq!(sub_specs.len(), 4);
    assert!(sub_specs
        .iter()
        .all(|(s, _)| s.detector == "WFI04" || s.detector == "WFI05"));

    // 4. NGC 6811 & M13 extended presets
    assert_eq!(
        resolve_preset_specs(&base_plan_opts("ngc6811"))
            .unwrap()
            .len(),
        18
    );
    assert_eq!(
        resolve_preset_specs(&base_plan_opts("m13")).unwrap().len(),
        18
    );

    // 5. Custom future 2027 Roman program prefix
    let mut custom = base_plan_opts("custom");
    custom.custom_s3_prefix = Some("roman/public/2027/L2/".to_string());
    custom.custom_program_id = Some("2027".to_string());
    custom.custom_region_id = Some("hltds-cosmos".to_string());
    custom.custom_filter = Some("F158".to_string());
    custom.detectors = vec!["wfi01".to_string(), "wfi18".to_string()];
    let custom_specs = resolve_preset_specs(&custom).unwrap();
    assert_eq!(custom_specs.len(), 2);
    assert_eq!(custom_specs[0].0.filter, "F158");
    assert_eq!(custom_specs[0].0.sector_id, "hltds-cosmos_2027_wfi01");
    assert_eq!(custom_specs[1].0.sector_id, "hltds-cosmos_2027_wfi18");

    // Reject invalid detector / traversal prefix
    assert!(normalize_detector_filter(&["WFI19".to_string()]).is_err());
    assert!(normalize_detector_filter(&["WFI00".to_string()]).is_err());
    let mut bad_custom = base_plan_opts("custom");
    bad_custom.custom_s3_prefix = Some("roman/public/../etc/".to_string());
    assert!(resolve_preset_specs(&bad_custom).is_err());
}

#[test]
fn cloud_security_validators_estimate_and_dry_run_gcp_launch() {
    // Reject shell injection & untrusted URLs
    assert!(validate_safe_id("run_id", "ok-run_1", 64).is_ok());
    assert!(validate_safe_id("run_id", "bad;rm -rf /", 64).is_err());
    assert!(validate_gcp_name("vm_name", "roman-lmc-01", 63).is_ok());
    assert!(validate_gcp_name("vm_name", "Bad_Upper", 63).is_err());
    assert!(validate_gcp_name("vm_name", "bad;cmd", 63).is_err());
    assert!(validate_gcs_uri("gs://roman-bucket/runs/r1").is_ok());
    assert!(validate_gcs_uri("gs://roman-bucket/runs/r1;whoami").is_err());
    assert!(validate_stsci_exposure_url(
        "https://stpubdata.s3.amazonaws.com/roman/public/1018/L2/r0101802001001001001_0001_wfi04_f146_cal.asdf"
    )
    .is_ok());
    assert!(validate_stsci_exposure_url("https://evil.example.com/a.asdf").is_err());
    assert!(validate_stsci_exposure_url(
        "https://stpubdata.s3.amazonaws.com/roman/public/1018/L2/a.asdf?x=1"
    )
    .is_err());

    // Build synthetic plan on disk and verify load + estimate + startup script + dry-run launch
    let target = CloudTarget {
        target_id: "lmc_1018_wfi04".to_string(),
        sector_id: "lmc_1018_wfi04".to_string(),
        program_id: "1018".to_string(),
        region_id: "lmc".to_string(),
        detector: "WFI04".to_string(),
        filter: "F146".to_string(),
        tile_gx: 15,
        tile_gy: 16,
        visit_group: "lmc_wfi04".to_string(),
        s3_prefix: "roman/public/1018/L2/r0101802001001".to_string(),
        exposure_urls: (1..=100)
            .map(|i| {
                format!(
                    "https://stpubdata.s3.amazonaws.com/roman/public/1018/L2/r0101802001001001001_{i:04}_wfi04_f146_cal.asdf"
                )
            })
            .collect(),
    };
    let est = estimate_cloud_workload(std::slice::from_ref(&target), 0, 16);
    assert_eq!(est.target_count, 1);
    assert_eq!(est.total_exposures, 100);
    assert!(est.estimated_download_gb > 20.0 && est.estimated_download_gb < 22.0);
    assert!(est.estimated_cost_usd_spot < est.estimated_cost_usd_ondemand);

    let plan = CloudWorkPlan {
        schema_version: CLOUD_PLAN_SCHEMA_VERSION,
        plan_id: "test-lmc-proof".to_string(),
        preset: "lmc-wfi04-proof".to_string(),
        created_at_utc: "2027-01-01T17:00:00Z".to_string(),
        contributor: "kkollsga".to_string(),
        aperture: "psf".to_string(),
        max_stars: 0,
        use_dumo: true,
        top_candidates: 0,
        chunk_size: 32,
        link_visits: true,
        detrend: true,
        targets: vec![target],
        estimate: est,
    };

    let tmp_dir = std::env::temp_dir().join(format!("roman_cloud_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let plan_path = tmp_dir.join("cloud_plan.json");
    std::fs::write(&plan_path, serde_json::to_vec_pretty(&plan).unwrap()).unwrap();

    let reloaded = load_cloud_work_plan(&plan_path).unwrap();
    assert_eq!(reloaded.plan_id, "test-lmc-proof");
    assert_eq!(reloaded.targets[0].exposure_urls.len(), 100);

    let launch_opts = GcpLaunchOptions {
        project: "roman-star-analyzer-2027".to_string(),
        zone: "us-east4-a".to_string(),
        machine_type: "n2-highcpu-16".to_string(),
        disk_gb: 200,
        disk_type: "pd-standard".to_string(),
        workers: 0,
        max_hours: 4,
        spot: false,
        auto_delete: true,
        upload_binary_archives: true,
        prune_local_epochs: false,
        repo_url: "https://github.com/kkollsga/roman-star-analyzer.git".to_string(),
        git_ref: "main".to_string(),
        bucket: None,
        run_id: Some("proof-run-1".to_string()),
        vm_name: Some("roman-proof-vm".to_string()),
        dry_run: true,
    };

    let script = render_gcp_startup_script(
        "roman-star-analyzer-2027-roman-cloud",
        "proof-run-1",
        "roman-proof-vm",
        "roman-star-analyzer-2027",
        "us-east4-a",
        &launch_opts,
    )
    .unwrap();
    assert!(script.contains("shutdown -h +240"));
    assert!(script.contains("git ls-remote"));
    assert!(script.contains("gcloud compute instances delete"));
    assert!(script.contains("/snap/bin"));

    let summary = launch_gcp_cloud_run(&plan_path, &launch_opts).unwrap();
    assert!(summary.dry_run);
    assert_eq!(summary.bucket, "roman-star-analyzer-2027-roman-cloud");
    assert_eq!(summary.vm_name, "roman-proof-vm");
    assert!(summary.status_command.contains("gcp-status"));
    assert!(summary.fetch_command.contains("gcp-fetch"));
    assert!(summary.destroy_command.contains("gcp-destroy"));

    // Fleet LPT splitting keeps paired visit_group targets on the same shard.
    let mut multi = plan.clone();
    multi.targets = vec![
        CloudTarget {
            target_id: "lmc_nov17_wfi04".to_string(),
            sector_id: "lmc_nov17_wfi04".to_string(),
            program_id: "1018".to_string(),
            region_id: "lmc".to_string(),
            detector: "WFI04".to_string(),
            filter: "F146".to_string(),
            tile_gx: 0,
            tile_gy: 0,
            visit_group: "lmc_wfi04".to_string(),
            s3_prefix: "roman/public/1018/L2/".to_string(),
            exposure_urls: vec![plan.targets[0].exposure_urls[0].clone(); 216],
        },
        CloudTarget {
            target_id: "lmc_nov29_wfi04".to_string(),
            sector_id: "lmc_nov29_wfi04".to_string(),
            program_id: "1018".to_string(),
            region_id: "lmc".to_string(),
            detector: "WFI04".to_string(),
            filter: "F146".to_string(),
            tile_gx: 0,
            tile_gy: 0,
            visit_group: "lmc_wfi04".to_string(),
            s3_prefix: "roman/public/1018/L2/".to_string(),
            exposure_urls: vec![plan.targets[0].exposure_urls[0].clone(); 648],
        },
        CloudTarget {
            target_id: "gbtds_f1_wfi01".to_string(),
            sector_id: "gbtds_f1_wfi01".to_string(),
            program_id: "1054".to_string(),
            region_id: "milky-way-heart".to_string(),
            detector: "WFI01".to_string(),
            filter: "F146".to_string(),
            tile_gx: 1,
            tile_gy: 1,
            visit_group: "gbtds_f1_wfi01".to_string(),
            s3_prefix: "roman/public/1054/L2/".to_string(),
            exposure_urls: vec![plan.targets[0].exposure_urls[0].clone(); 35],
        },
    ];
    let split = roman_star_analyzer::cloud::split_work_plan_for_fleet(&multi, 2);
    assert_eq!(split.len(), 2);
    assert_eq!(split[0].targets.len(), 2);
    assert_eq!(split[0].targets[0].visit_group, "lmc_wfi04");
    assert_eq!(split[0].targets[1].visit_group, "lmc_wfi04");
    assert_eq!(split[1].targets.len(), 1);
    assert_eq!(split[1].targets[0].sector_id, "gbtds_f1_wfi01");

    // Multi-pointing visit sector IDs stay valid handles (<= 24 ASCII chars).
    let m13_v2 = roman_star_analyzer::cloud::make_visit_sector_id("m13_1055_wfi01", "02");
    assert_eq!(m13_v2, "m13_1055_v02_wfi01");
    assert!(roman_star_analyzer::share::is_valid_handle(&m13_v2));
    let ngc_v4 = roman_star_analyzer::cloud::make_visit_sector_id("ngc6811_1043_wfi18", "04");
    assert_eq!(ngc_v4, "ngc6811_1043_v04_wfi18");
    assert!(roman_star_analyzer::share::is_valid_handle(&ngc_v4));
    let long_v =
        roman_star_analyzer::cloud::make_visit_sector_id("very_long_program_name_wfi18", "09");
    assert!(long_v.len() <= 24);
    assert!(roman_star_analyzer::share::is_valid_handle(&long_v));

    // Wave 1 star=103506 regression: flat 200-epoch star with 2 noisy dips + 1 cosmic ray MUST
    // NOT trigger the sustained-outburst floor guard and invert into a fake +600% explosion!
    let mut flat_flux = vec![6.8f32; 200];
    flat_flux[40] = 0.85;
    flat_flux[95] = 0.90;
    flat_flux[120] = 62.0;
    let clean_all = vec![true; 200];
    let hrs: Vec<f64> = (0..200).map(|i| i as f64 * 0.035).collect();
    let base = roman_star_analyzer::timeseries::estimate_robust_baseline_flux(
        &flat_flux,
        &clean_all,
        Some(&hrs),
        Some(6.8),
    )
    .unwrap();
    assert!(
        (base - 6.8).abs() < 0.25,
        "Flat star baseline must stay ~6.8, got {base}"
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}
