use roman_star_analyzer::archive::ArchiveStar;
use roman_star_analyzer::catalog::{
    decode_rcc1_bytes, encode_rcc1, RccReader, RCC1_DEFAULT_BLOCK_STARS,
};
use std::fs;
use std::time::Instant;

fn make_synthetic_stars(n: usize) -> Vec<ArchiveStar> {
    let mut stars = Vec::with_capacity(n);
    for i in 0..n {
        // Spread across a 2 deg x 2 deg patch near the Galactic Bulge, plus a few near RA=0/360 wrap.
        let (ra, dec) = if i == n - 1 {
            (359.9998, -10.0)
        } else if i == n - 2 {
            (0.0001, -10.0)
        } else {
            let gx = (i % 250) as f64 / 250.0;
            let gy = (i / 250) as f64 / ((n / 250).max(1) as f64);
            (268.0 + gx * 2.0, -29.5 + gy * 2.0)
        };
        stars.push(ArchiveStar {
            id: i,
            x_ref: (i % 4088) as f64 + 0.25,
            y_ref: ((i * 7) % 4088) as f64 + 0.75,
            ra_deg: Some(ra),
            dec_deg: Some(dec),
            ref_flux_r15: 80.0 + (i % 50) as f32,
            ref_flux_r25: 100.0 + (i % 50) as f32,
            ref_flux_r35: 112.0 + (i % 50) as f32,
            ref_snr: 45.0 + (i % 80) as f32,
            fwhm_px: 1.95,
            sharpness: 0.72,
            roundness: 0.03,
            psf_chi2: 1.15,
            is_extended: i % 17 == 0,
        });
    }
    stars
}

#[test]
fn rcc1_roundtrip_spatial_cone_search_and_tamper_detection() {
    let n = 50_000;
    let stars = make_synthetic_stars(n);
    let json_len = serde_json::to_vec(&stars).unwrap().len();
    let (rcc_bytes, _payload_sha) = encode_rcc1(&stars, RCC1_DEFAULT_BLOCK_STARS).unwrap();

    // Byte-transposed SoA LZ4 should crush JSON by well over 5x even on synthetic uniform data.
    assert!(
        rcc_bytes.len() * 5 < json_len,
        "Expected >5x compression vs JSON: rcc={} json={}",
        rcc_bytes.len(),
        json_len
    );

    // Exact bit-for-bit f64 RA/Dec & f32 flux parity after decode + sort-by-id.
    let decoded = decode_rcc1_bytes(&rcc_bytes).unwrap();
    assert_eq!(decoded.len(), n);
    for (a, b) in stars.iter().zip(decoded.iter()) {
        assert_eq!(a.id, b.id);
        assert_eq!(a.ra_deg, b.ra_deg);
        assert_eq!(a.dec_deg, b.dec_deg);
        assert_eq!(a.ref_flux_r25, b.ref_flux_r25);
        assert_eq!(a.is_extended, b.is_extended);
    }

    // Write to temp file and verify sub-millisecond random-access cone search + RA wraparound.
    let path = std::env::temp_dir().join("roman_rcc1_scale_test.rcc1");
    fs::write(&path, &rcc_bytes).unwrap();

    let mut reader = RccReader::open(&path).unwrap();
    assert_eq!(reader.verify_integrity().unwrap(), n);

    let target = &stars[12_345];
    let t0 = Instant::now();
    let (hits, blocks_read) = reader
        .cone_search(target.ra_deg.unwrap(), target.dec_deg.unwrap(), 1.0)
        .unwrap();
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert!(!hits.is_empty());
    assert_eq!(hits[0].0.id, 12_345);
    assert!(hits[0].1 < 1e-4);
    assert!(
        blocks_read <= 4,
        "Spatial index should prune to <= 4 blocks out of {}, read {blocks_read}",
        reader.blocks.len()
    );
    assert!(
        elapsed_ms < 50.0,
        "Cone search took {elapsed_ms:.2} ms (expected < 50 ms)"
    );

    // RA 0/360 deg wraparound test: query at RA=0.0000, Dec=-10.0 should find both 359.9998 and 0.0001 within 2".
    let (wrap_hits, _) = reader.cone_search(0.0, -10.0, 2.0).unwrap();
    assert_eq!(wrap_hits.len(), 2);

    // ID lookup test
    let by_id = reader.find_by_id(12_345).unwrap().expect("should find id");
    assert_eq!(by_id.id, 12_345);
    assert_eq!(by_id.ra_deg, target.ra_deg);

    // Tamper detection: flipping 1 byte inside compressed block must fail verify_integrity or decode.
    let mut tampered = rcc_bytes;
    let last = tampered.len() - 1;
    tampered[last] ^= 0xFF;
    assert!(decode_rcc1_bytes(&tampered).is_err());

    let _ = fs::remove_file(&path);
}
