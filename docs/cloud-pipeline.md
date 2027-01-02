# Reusable GCP Cloud Pipeline for Roman Space Telescope Releases

Everything needed to run uncapped, photon-limited (`det-v11` `--detrend`) surveys on NASA STScI's public S3 archive is built directly into the single `roman-star-analyzer` Rust binary (`src/cloud.rs`) — **zero algorithm duplication** and **zero SSH required**.

## Why This Pipeline Scales to Future 2027–2031 Roman Releases
- **Any future program / filter / sky field:** Use `--preset custom --s3-prefix roman/public/<PROGRAM>/L2/ --program-id <ID> --region-id <NAME> --filter <F062..F213>` (plus optional `--detectors wfi01..wfi18`).
- **Automatic GCS binary caching by commit SHA:** The first VM compiles the Linux release binary once (~4 min) and caches it in `gs://<project>-roman-cloud/bin/`. Every subsequent VM in a fleet starts ingesting in ~25 seconds.
- **Dynamic CPU scaling & SSD I/O tuning:** Workers dynamically scale `ROMAN_THREADS` to `n_cpus / active_workers` so tail stragglers burst to 100% of all vCPUs, and single-block `dynamic_block_stars` (`160M` star-epochs) keeps 648+ epoch analysis CPU-bound on `80 GB pd-balanced` SSD (`~$0.13–$0.16` per 648-epoch chip on Spot).
- **Cost & safety guardrails:** Every VM runs with `--spot`, `--max-hours` hard auto-shutdown, `--thin-only`, `--prune-local-epochs`, and automatic self-deletion on completion (`$0.00/hr` idle cost).

## Quickstart for Any New Roman Data Release

### 1. Plan & Shard a New Release
```bash
# Discover all L2 exposures on STScI S3 for a new Roman program (e.g. Program 2027, F146)
./target/release/roman-star-analyzer cloud plan \
  --preset custom \
  --s3-prefix roman/public/2027/L2/ \
  --program-id 2027 \
  --region-id gbtds-s1 \
  --filter F146 \
  --contributor <github-handle> \
  --out out/plan_2027.json

# Split into N balanced VM shards (keeps paired visits on the same VM for link-visits)
./target/release/roman-star-analyzer cloud fleet-split \
  --plan out/plan_2027.json \
  --shards 6 \
  --out-dir out/fleet_2027
```

### 2. Launch SSD Spot VMs (Spread Across `us-east4` and `us-east1`)
Both `us-east4` (Virginia) and `us-east1` (South Carolina) sit next to NASA STScI's AWS `us-east-1` S3 bucket (`$0` inbound ingress) and each has its own `500 GB` `SSD_TOTAL_GB` quota (`6 × 80 GB = 480 GB` per region → up to **12 simultaneous SSD VMs = 192 vCPUs**):

```bash
./target/release/roman-star-analyzer cloud gcp-launch \
  --plan out/fleet_2027/shard_01.json \
  --project <gcp-project-id> \
  --zone us-east4-a \
  --machine-type n2-highcpu-16 \
  --disk-gb 80 \
  --disk-type pd-balanced \
  --workers 2 \
  --max-hours 4 \
  --spot \
  --thin-only \
  --prune-local-epochs \
  --git-ref main \
  --run-id run-2027-s01 \
  --vm-name roman-2027-s01
```

> **Important:** Always use `--disk-type pd-balanced` (never `pd-standard` HDD, which throttles to 14 MB/s and stalls deep 600+ epoch analysis at <1% CPU).

### 3. Monitor & Fetch Results
```bash
# Check live GCS progress & VM status (zero SSH)
./target/release/roman-star-analyzer cloud gcp-status \
  --project <gcp-project-id> --zone us-east4-a --run-id run-2027-s01 --vm roman-2027-s01

# Download thin shards & cross-visit links (macOS external-drive safe flags)
CLOUDSDK_STORAGE_SLICED_OBJECT_DOWNLOAD_THRESHOLD=0 \
CLOUDSDK_STORAGE_CHECK_HASHES=never \
./target/release/roman-star-analyzer cloud gcp-fetch \
  --project <gcp-project-id> --run-id run-2027-s01 --out out/cloud_runs/run-2027-s01
```
