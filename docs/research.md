# Research notes

[简体中文](research.zh-CN.md)

Use the [format guide](FORMAT_SUPPORT.md) for the supported layouts and the [compatibility results](COMPATIBILITY.md) for device and CI coverage. The [vendor contracts](../evidence/contracts/vendors/) record byte-level requirements, sample origins, and observations from vendor components. Their [schema](../evidence/contracts/schema.json) defines the recorded fields. The [fixture manifest](../fixtures/manifest.json) identifies the originals by hash.

## Reference comparisons

- [Google comparison](../scripts/google_differential.py) runs the same inputs through pinned Google reference code and LibLivePhoto. The [Google coverage notes](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/GOOGLE_CORE_COVERAGE.md) map the compared operations.
- [MP4 remux comparison](../scripts/mp4_differential.py) compares sample and container behavior. The [remux record](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/mp4-remux-d5729c7.json) identifies the compared revisions and results.
- [Syntax fixtures](../fixtures/syntax/README.md) record how to regenerate the owned ICC, AAC, compact-index, and timed metadata inputs. The syntax suite compares packet hashes, exact times, and byte offsets with an independent demuxer.

## Recorded observations

- [Vendor and platform notes](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/VENDORS.md) index the research by format. The [vendor capture inventory](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/VENDOR_RESEARCH_20261019.md) records sample origins and observed layouts.
- [Samsung SEF notes](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/SAMSUNG_SEF_SPEC.md) cover trailer and directory syntax. [Component observations](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/SAMSUNG_APK_ROUND7.md) identify the package versions and static selection rules.
- [Standards checks](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/NORMATIVE_CONFORMANCE.md) record the source editions and the implemented checks. [Core integration](CORE_INTEGRATION.md#conformance-profiles) describes the caller-facing profiles.
- [Portable checks](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/stable-baseline-4848e5f.json) and [mobile and SDK checks](https://github.com/21Z121Z1/LibLivePhoto/blob/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence/mobile-and-sdk-d5729c7.json) identify the checked revisions, jobs, and reports.

The [evidence tree at `2fb5488`](https://github.com/21Z121Z1/LibLivePhoto/tree/2fb54887aba91c0fbb607120038b93afc7dca8f0/evidence) retains the complete historical notes, source inventories, and receipts. Follow [Verification](VERIFICATION.md) to produce a receipt for the current checkout.
