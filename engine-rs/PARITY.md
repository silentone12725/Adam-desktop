# Go to Rust test parity

One row per Go test, fuzz target, benchmark and example in the `engine` module
(default build plus `-tags adamplay_backend`). The `package`, `test`, `kind` and
`file` columns are generated; `behaviour`, `status`, `rust_tests` and `reason`
are edited by hand and survive `sync`.

- Inventory: `scripts/go-test-inventory.sh` writes `engine-rs/parity/go-tests.tsv`.
- Update: `python3 -I scripts/parity.py sync`.
- Validate: `python3 -I scripts/parity.py check` (`--no-cargo` skips the Rust test lookup).

Statuses:

- `open`: not yet looked at or not yet ported. A `hint:` in `reason` notes a build constraint or a tag-only test.
- `ported`: has a Rust counterpart; list its id(s) in `rust_tests` (comma separated, as printed by `cargo test --workspace -- --list`).
- `covered-by-another-test`: the behaviour is asserted by other Rust test(s); list them in `rust_tests` and state the behaviour in `behaviour`.
- `inapplicable`: needs no Rust test; `reason` is one of `go-runtime`, `race-or-pprof`, `build-tag-variant`, `other-os-stub`, `go-library-test`, `benchmark`; `rust_tests` stays empty.

A file cell of `(removed from Go)` means the Go test no longer exists; delete the row once its Rust test is dealt with.

## Summary

| package | total | open | ported | covered | inapplicable |
|---|---|---|---|---|---|
| engine/cmd | 90 | 90 | 0 | 0 | 0 |
| engine/core/apple | 13 | 13 | 0 | 0 | 0 |
| engine/core/archtest | 13 | 13 | 0 | 0 | 0 |
| engine/core/autoeq | 2 | 2 | 0 | 0 | 0 |
| engine/core/cavern | 7 | 7 | 0 | 0 | 0 |
| engine/core/diskcache | 15 | 15 | 0 | 0 | 0 |
| engine/core/drm | 88 | 88 | 0 | 0 | 0 |
| engine/core/e2e | 10 | 10 | 0 | 0 | 0 |
| engine/core/export | 79 | 79 | 0 | 0 | 0 |
| engine/core/fairplay | 32 | 32 | 0 | 0 | 0 |
| engine/core/ffmpeg | 2 | 2 | 0 | 0 | 0 |
| engine/core/hls | 36 | 36 | 0 | 0 | 0 |
| engine/core/library | 8 | 8 | 0 | 0 | 0 |
| engine/core/media | 1 | 1 | 0 | 0 | 0 |
| engine/core/pipeline | 14 | 14 | 0 | 0 | 0 |
| engine/core/playback | 55 | 55 | 0 | 0 | 0 |
| engine/core/prefetch | 15 | 15 | 0 | 0 | 0 |
| engine/core/vlc | 5 | 5 | 0 | 0 | 0 |
| engine/internal/appdir | 6 | 6 | 0 | 0 | 0 |
| engine/internal/m3u8safe | 2 | 2 | 0 | 0 | 0 |
| engine/internal/pq | 10 | 10 | 0 | 0 | 0 |
| engine/internal/ring | 6 | 6 | 0 | 0 | 0 |
| engine/utils/aacstream | 50 | 50 | 0 | 0 | 0 |
| engine/utils/aacstream/cdm | 10 | 10 | 0 | 0 | 0 |
| engine/utils/alacstream | 20 | 20 | 0 | 0 | 0 |
| engine/utils/ampapi | 2 | 2 | 0 | 0 | 0 |
| engine/utils/lyrics | 4 | 4 | 0 | 0 | 0 |
| engine/utils/mvlabel | 1 | 1 | 0 | 0 | 0 |
| **all** | 596 | 596 | 0 | 0 | 0 |

## Ledger

| package | test | kind | file | behaviour | status | rust_tests | reason |
|---|---|---|---|---|---|---|---|
| engine/cmd | TestALACGate_BackgroundParksUntilForegroundHasStartBytes | Test | engine/cmd/alacgate_test.go:37 |  | open |  |  |
| engine/cmd | TestALACGate_ContextCancelUnparks | Test | engine/cmd/alacgate_test.go:87 |  | open |  |  |
| engine/cmd | TestALACGate_DoneReleases | Test | engine/cmd/alacgate_test.go:58 |  | open |  |  |
| engine/cmd | TestALACGate_NewForegroundSupersedes | Test | engine/cmd/alacgate_test.go:79 |  | open |  |  |
| engine/cmd | TestALACGate_NilIsTransparent | Test | engine/cmd/alacgate_test.go:105 |  | open |  |  |
| engine/cmd | TestALACGate_NoHoldNeverParks | Test | engine/cmd/alacgate_test.go:72 |  | open |  |  |
| engine/cmd | TestAllowLocalOriginsOptIn | Test | engine/cmd/cors_guard_test.go:138 |  | open |  |  |
| engine/cmd | TestArtworkSizeClamp_AboveMax | Test | engine/cmd/http_middleware_test.go:105 |  | open |  |  |
| engine/cmd | TestArtworkSizeClamp_BelowMin | Test | engine/cmd/http_middleware_test.go:93 |  | open |  |  |
| engine/cmd | TestArtworkSizeClamp_InRange | Test | engine/cmd/http_middleware_test.go:114 |  | open |  |  |
| engine/cmd | TestCORSGuard | Test | engine/cmd/cors_guard_test.go:11 |  | open |  |  |
| engine/cmd | TestCatalogIDRe | Test | engine/cmd/vlcgate_test.go:49 |  | open |  |  |
| engine/cmd | TestCatalogParamsValidation | Test | engine/cmd/cors_guard_test.go:54 |  | open |  |  |
| engine/cmd | TestCircuitBreakerStates | Test | engine/cmd/cors_guard_test.go:113 |  | open |  |  |
| engine/cmd | TestCircuitBreaker_ConcurrentSafe | Test | engine/cmd/circuitbreaker_test.go:64 |  | open |  |  |
| engine/cmd | TestCircuitBreaker_RecordSuccessClearsFailures | Test | engine/cmd/circuitbreaker_test.go:51 |  | open |  |  |
| engine/cmd | TestCircuitBreaker_ResetsAfterTimeout | Test | engine/cmd/circuitbreaker_test.go:34 |  | open |  |  |
| engine/cmd | TestCircuitBreaker_StartsClose | Test | engine/cmd/circuitbreaker_test.go:8 |  | open |  |  |
| engine/cmd | TestCircuitBreaker_TripsAtThreshold | Test | engine/cmd/circuitbreaker_test.go:18 |  | open |  |  |
| engine/cmd | TestContentFailuresDoNotAccumulate | Test | engine/cmd/handlers_playback_test.go:133 | A content failure must actively RESET the breaker, since it proves the | open |  |  |
| engine/cmd | TestCountingWriterCountsBytesActuallyWritten | Test | engine/cmd/handlers_playback_test.go:213 |  | open |  |  |
| engine/cmd | TestDRMAvailabilityIsReportedForABuildWithoutDRM | Test | engine/cmd/handlers_status_flags_test.go:12 | Without a DRM manager (a build without adamplay_backend) the session can never become ready, which the rest | open |  |  |
| engine/cmd | TestDirectSeekDisabledByRequestOrEnv | Test | engine/cmd/vseg_direct_test.go:207 |  | open |  |  |
| engine/cmd | TestDirectSeekServesFragmentsWithoutFFmpeg | Test | engine/cmd/vseg_direct_test.go:142 |  | open |  |  |
| engine/cmd | TestDiskAudioCache_TailErrorsOnDiscard | Test | engine/cmd/export_cache_test.go:59 |  | open |  |  |
| engine/cmd | TestDiskAudioCache_TailOnlyWhileStreaming | Test | engine/cmd/export_cache_test.go:11 |  | open |  |  |
| engine/cmd | TestEpoch_AdvanceIncrementsGeneration | Test | engine/cmd/lifecycle_test.go:20 |  | open |  |  |
| engine/cmd | TestEpoch_CurrentReturnsLatest | Test | engine/cmd/lifecycle_test.go:35 |  | open |  |  |
| engine/cmd | TestEpoch_SinceIsRecentTimestamp | Test | engine/cmd/lifecycle_test.go:44 |  | open |  |  |
| engine/cmd | TestEpoch_StartsAtGenerationOne | Test | engine/cmd/lifecycle_test.go:10 |  | open |  |  |
| engine/cmd | TestEventBus_ConcurrentEmitAndSubscribe | Test | engine/cmd/eventbus_test.go:153 |  | open |  |  |
| engine/cmd | TestEventBus_EmitDeliveredToSubscriber | Test | engine/cmd/eventbus_test.go:15 |  | open |  |  |
| engine/cmd | TestEventBus_IDsMonotonicallyIncreasing | Test | engine/cmd/eventbus_test.go:31 |  | open |  |  |
| engine/cmd | TestEventBus_LastEventIDFromBeforeARestartIsTruncated | Test | engine/cmd/eventbus_test.go:218 | After an engine restart event IDs start over, so a client's Last-Event-ID can be | open |  |  |
| engine/cmd | TestEventBus_NoReplayOnFirstConnect | Test | engine/cmd/eventbus_test.go:85 |  | open |  |  |
| engine/cmd | TestEventBus_ReplayAfterReconnect | Test | engine/cmd/eventbus_test.go:55 |  | open |  |  |
| engine/cmd | TestEventBus_RingBoundsEmptyBus | Test | engine/cmd/eventbus_test.go:113 |  | open |  |  |
| engine/cmd | TestEventBus_RingBoundsNonEmpty | Test | engine/cmd/eventbus_test.go:121 |  | open |  |  |
| engine/cmd | TestEventBus_SlowConsumerIsDisconnected | Test | engine/cmd/eventbus_test.go:180 | A consumer that stops reading must be disconnected, not silently dropped from: it | open |  |  |
| engine/cmd | TestEventBus_TruncatedWhenRingEvicted | Test | engine/cmd/eventbus_test.go:98 |  | open |  |  |
| engine/cmd | TestEventBus_UnsubscribeClosesChan | Test | engine/cmd/eventbus_test.go:136 |  | open |  |  |
| engine/cmd | TestFmtArtworkURL_SubstitutesSize | Test | engine/cmd/http_middleware_test.go:66 |  | open |  |  |
| engine/cmd | TestFmtArtworkURL_ZeroWidth | Test | engine/cmd/http_middleware_test.go:75 |  | open |  |  |
| engine/cmd | TestHandleExportPriority_BadRequestAndNotFound | Test | engine/cmd/handlers_export_test.go:14 | Queue semantics (200/409 paths) are covered in core/export; this pins the | open |  |  |
| engine/cmd | TestHandleMetrics_ResponseShape | Test | engine/cmd/http_middleware_test.go:177 |  | open |  |  |
| engine/cmd | TestHandshakeNoiseFilterDropsOnlyEOFHandshakes | Test | engine/cmd/handlers_vlc_test.go:72 |  | open |  |  |
| engine/cmd | TestImprovement02_TranscodePathAdvertisesNoRanges | Test | engine/cmd/improvements_decision_test.go:31 | ── #2 The live video/transcode path advertises no byte ranges ── | open |  |  |
| engine/cmd | TestImprovement04_CoalescingIsSafeAtFragmentBoundaries | Test | engine/cmd/flush_coalescing_decision_test.go:66 |  | open |  |  |
| engine/cmd | TestImprovement04_FlushesOnEveryWrite | Test | engine/cmd/improvements_decision_test.go:51 | ── #4 firstByteWriter flushes on every write ── | open |  |  |
| engine/cmd | TestInvalidateALACCacheRemovesOnlyALACFilesOnce | Test | engine/cmd/handlers_vlc_test.go:13 |  | open |  |  |
| engine/cmd | TestInvalidateALACCacheToleratesMissingDir | Test | engine/cmd/handlers_vlc_test.go:48 |  | open |  |  |
| engine/cmd | TestItunLive | Test | engine/cmd/itun_live_test.go:22 | Live check of the itun progressive-MV path against Apple, with the DRM session on disk. | open |  | hint: tag-only; build: adamplay_backend && itunlive |
| engine/cmd | TestLifecycle_DRMReadySinceZeroBeforeReady | Test | engine/cmd/lifecycle_test.go:56 |  | open |  |  |
| engine/cmd | TestLifecycle_OnDRMStateChangedIdempotent | Test | engine/cmd/lifecycle_test.go:124 |  | open |  |  |
| engine/cmd | TestLifecycle_OnFairPlayReadyCancelsOldTimer | Test | engine/cmd/lifecycle_test.go:104 |  | open |  |  |
| engine/cmd | TestLifecycle_OnFairPlayReadySchedulesCallback | Test | engine/cmd/lifecycle_test.go:81 |  | open |  |  |
| engine/cmd | TestLifecycle_OnFairPlayReadySetsTimestamp | Test | engine/cmd/lifecycle_test.go:64 |  | open |  |  |
| engine/cmd | TestListenerAdmitsOwnUserAndDropsOthers | Test | engine/cmd/peercred_test.go:48 |  | open |  |  |
| engine/cmd | TestListenerClosesRefusedConnections | Test | engine/cmd/peercred_test.go:88 |  | open |  |  |
| engine/cmd | TestLyricsParamsValidation | Test | engine/cmd/cors_guard_test.go:89 |  | open |  |  |
| engine/cmd | TestMVAudioStreamDefersHeadersUntilFirstByte | Test | engine/cmd/handlers_playback_test.go:176 |  | open |  |  |
| engine/cmd | TestMaxBytesReader_ExactSizeBodyAccepted | Test | engine/cmd/http_middleware_test.go:42 |  | open |  |  |
| engine/cmd | TestMaxBytesReader_OversizedBodyRejects | Test | engine/cmd/http_middleware_test.go:31 |  | open |  |  |
| engine/cmd | TestMaxBytesReader_SmallBodyAccepted | Test | engine/cmd/http_middleware_test.go:53 |  | open |  |  |
| engine/cmd | TestOpenFailureClassification | Test | engine/cmd/handlers_playback_test.go:24 | The session-open circuit breaker fails EVERY subsequent open (songs included) | open |  |  |
| engine/cmd | TestParseSeekSeconds | Test | engine/cmd/vlcgate_test.go:38 |  | open |  |  |
| engine/cmd | TestPeerSIDMatchAcceptsAClientRunningAsTheSameUser | Test | engine/cmd/peercred_windows_test.go:11 | A client in this very process runs as the engine's own user, so the check must accept it. | open |  | hint: tag-only; build: windows |
| engine/cmd | TestPeerUIDFindsTheClientOnALoopbackConnection | Test | engine/cmd/peercred_test.go:14 | The kernel's socket table must tell us the uid of the client on a real loopback | open |  |  |
| engine/cmd | TestPickedExportRoots | Test | engine/cmd/export_picked_test.go:9 |  | open |  |  |
| engine/cmd | TestPinnedCancelKeepsFileReadableAfterCommit | Test | engine/cmd/vseg_pin_test.go:14 | A fragment request arriving after the producer committed must still read the | open |  |  |
| engine/cmd | TestPlaybackLive | Test | engine/cmd/playback_live_test.go:43 | Live check of the real playback pipeline against Apple: open a session, stream it through the | open |  | hint: tag-only; build: adamplay_backend && drmlive |
| engine/cmd | TestPlaybackTouchKeepsSessionAlive | Test | engine/cmd/handlers_playback_test.go:227 |  | open |  |  |
| engine/cmd | TestRecommendationsMapsUpstreamErrors | Test | engine/cmd/handlers_recommendations_test.go:89 |  | open |  |  |
| engine/cmd | TestRecommendationsProxiesAndSendsTokens | Test | engine/cmd/handlers_recommendations_test.go:35 |  | open |  |  |
| engine/cmd | TestRecommendationsRoutesToKindPaths | Test | engine/cmd/handlers_recommendations_test.go:55 |  | open |  |  |
| engine/cmd | TestRecommendationsValidationAndAuth | Test | engine/cmd/handlers_recommendations_test.go:71 |  | open |  |  |
| engine/cmd | TestRequireToken | Test | engine/cmd/peercred_test.go:111 |  | open |  |  |
| engine/cmd | TestResponsesAreNosniff | Test | engine/cmd/cors_guard_test.go:78 |  | open |  |  |
| engine/cmd | TestSessionReleaseStopsVsegProducers | Test | engine/cmd/vseg_direct_test.go:231 | A session that goes away without a DELETE (expiry, reaper) must still stop its vseg | open |  |  |
| engine/cmd | TestStartVsegSessionDirectReportsPlanFailure | Test | engine/cmd/vseg_direct_test.go:221 |  | open |  |  |
| engine/cmd | TestStreamsFromTraits_AAConlyBaseline | Test | engine/cmd/http_middleware_test.go:124 |  | open |  |  |
| engine/cmd | TestStreamsFromTraits_Atmos | Test | engine/cmd/http_middleware_test.go:148 |  | open |  |  |
| engine/cmd | TestStreamsFromTraits_HiRes | Test | engine/cmd/http_middleware_test.go:159 |  | open |  |  |
| engine/cmd | TestStreamsFromTraits_Lossless | Test | engine/cmd/http_middleware_test.go:134 |  | open |  |  |
| engine/cmd | TestToolsReportsFFmpegAvailabilityHonestly | Test | engine/cmd/handlers_status_flags_test.go:37 |  | open |  |  |
| engine/cmd | TestVLCEndpointsWithoutLibVLC | Test | engine/cmd/handlers_vlc_test.go:53 | Without libvlc every VLC endpoint must answer 503, not panic on a nil player. | open |  |  |
| engine/cmd | TestVLCGate | Test | engine/cmd/vlcgate_test.go:8 |  | open |  |  |
| engine/cmd | TestVLCGateConcurrent | Test | engine/cmd/vlcgate_test.go:27 |  | open |  |  |
| engine/cmd | TestVsegCodecIsCopyable | Test | engine/cmd/vseg_direct_test.go:196 |  | open |  |  |
| engine/cmd | TestWaitForGrowth | Test | engine/cmd/vseg_wait_test.go:11 |  | open |  |  |
| engine/core/apple | TestDeclaredDurationMs | Test | engine/core/apple/duration_test.go:5 |  | open |  |  |
| engine/core/apple | TestDescribeVariantsListsEachTierWithItsProtection | Test | engine/core/apple/videofallback_test.go:151 |  | open |  |  |
| engine/core/apple | TestExtractALACQuality_HiRes | Test | engine/core/apple/apple_test.go:42 |  | open |  |  |
| engine/core/apple | TestExtractALACQuality_Standard | Test | engine/core/apple/apple_test.go:51 |  | open |  |  |
| engine/core/apple | TestFmtArtwork | Test | engine/core/apple/apple_test.go:60 |  | open |  |  |
| engine/core/apple | TestFmtArtwork_NoPlaceholders | Test | engine/core/apple/apple_test.go:69 |  | open |  |  |
| engine/core/apple | TestQualityLineSaysWhatWasRequestedAndWhatPlays | Test | engine/core/apple/videofallback_test.go:127 |  | open |  |  |
| engine/core/apple | TestTraitSet | Test | engine/core/apple/apple_test.go:21 |  | open |  |  |
| engine/core/apple | TestTraitSet_Empty | Test | engine/core/apple/apple_test.go:34 |  | open |  |  |
| engine/core/apple | TestVideoOpenDoesNotFallBackOnOtherErrors | Test | engine/core/apple/videofallback_test.go:103 | Only a refusal moves down a tier; a network failure or a cancelled open is reported as it is. | open |  |  |
| engine/core/apple | TestVideoOpenFailsWhenEveryTierIsRefused | Test | engine/core/apple/videofallback_test.go:87 |  | open |  |  |
| engine/core/apple | TestVideoOpenFallsBackWhenTheLicenceIsRefused | Test | engine/core/apple/videofallback_test.go:42 |  | open |  |  |
| engine/core/apple | TestVideoOpenKeepsWorkingDownTheTiers | Test | engine/core/apple/videofallback_test.go:73 |  | open |  |  |
| engine/core/archtest | TestArchAppleDoesNotImportRunv3 | Test | engine/core/archtest/arch_test.go:88 |  | open |  |  |
| engine/core/archtest | TestArchDRMDoesNotImportFairplay | Test | engine/core/archtest/arch_test.go:137 | TestArchDRMDoesNotImportFairplay: engine/drm must not import engine/fairplay. | open |  |  |
| engine/core/archtest | TestArchEngineDoesNotDirectlyImportStructs | Test | engine/core/archtest/arch_test.go:176 | TestArchEngineDoesNotDirectlyImportConfig: engine packages must not | open |  |  |
| engine/core/archtest | TestArchEngineDoesNotImportCmd | Test | engine/core/archtest/arch_test.go:124 | TestArchEngineDoesNotImportCmd: engine packages must never import cmd/* | open |  |  |
| engine/core/archtest | TestArchEngineDoesNotImportTUI | Test | engine/core/archtest/arch_test.go:154 | TestArchEngineDoesNotImportTUI: engine packages must never import the TUI | open |  |  |
| engine/core/archtest | TestArchExportDoesNotDirectlyImportEngineInternals | Test | engine/core/archtest/arch_test.go:210 | TestArchExportDoesNotDirectlyImportEngineInternals: engine/export interacts | open |  |  |
| engine/core/archtest | TestArchFairplayDoesNotImportDRM | Test | engine/core/archtest/arch_test.go:146 | TestArchFairplayDoesNotImportDRM: engine/fairplay must not import engine/drm. | open |  |  |
| engine/core/archtest | TestArchHLSDoesNotImportRunv3 | Test | engine/core/archtest/arch_test.go:94 |  | open |  |  |
| engine/core/archtest | TestArchMediaHasNoAppleSpecificDeps | Test | engine/core/archtest/arch_test.go:102 | TestArchMediaHasNoAppleSpecificDeps: engine/media is the provider-agnostic | open |  |  |
| engine/core/archtest | TestArchNoCycles | Test | engine/core/archtest/arch_test.go:114 | TestArchNoCycles: `go build ./...` succeeds (import cycles fail the build). | open |  |  |
| engine/core/archtest | TestArchPlaybackDoesNotImportRunv3 | Test | engine/core/archtest/arch_test.go:82 |  | open |  |  |
| engine/core/archtest | TestArchRunv2ImportedOnlyByFairplay | Test | engine/core/archtest/arch_test.go:192 | TestArchAlacstreamImportedOnlyByFairplay: only engine/fairplay may import | open |  |  |
| engine/core/archtest | TestArchRunv3ImportedOnlyByFairplay | Test | engine/core/archtest/arch_test.go:68 | TestArchRunv3ImportedOnlyByFairplay: among engine packages, only | open |  |  |
| engine/core/autoeq | TestAPORoundTrip | Test | engine/core/autoeq/apo_test.go:10 | ExportAPO and parseAPO are the two halves of EqualizerAPO text import/export; what one | open |  |  |
| engine/core/autoeq | TestParseAPORejectsTextWithoutFilters | Test | engine/core/autoeq/apo_test.go:41 |  | open |  |  |
| engine/core/cavern | TestCavernBinaryAndStreamWithoutServer | Test | engine/core/cavern/cavern_test.go:165 |  | open |  |  |
| engine/core/cavern | TestEnsureHRTFEnablesHeadphoneVirtualizer | Test | engine/core/cavern/cavern_test.go:134 |  | open |  |  |
| engine/core/cavern | TestFeedSocketFramesInputAndEndsWithEOF | Test | engine/core/cavern/cavern_test.go:97 |  | open |  |  |
| engine/core/cavern | TestFeedSocketReportsSourceError | Test | engine/core/cavern/cavern_test.go:124 |  | open |  |  |
| engine/core/cavern | TestReadSocketCopiesChunksUntilEOS | Test | engine/core/cavern/cavern_test.go:57 |  | open |  |  |
| engine/core/cavern | TestReadSocketErrors | Test | engine/core/cavern/cavern_test.go:73 |  | open |  |  |
| engine/core/cavern | TestStreamingWAVHeader | Test | engine/core/cavern/cavern_test.go:36 |  | open |  |  |
| engine/core/diskcache | TestAAC_TTFB_StreamingVsFullDownload | Test | engine/core/diskcache/aac_ttfb_decision_test.go:43 |  | open |  |  |
| engine/core/diskcache | TestCommitKeepsKeyClaimedUntilRenamed | Test | engine/core/diskcache/streaming_test.go:278 | While a writer is committing, the key must stay claimed until the rename is | open |  |  |
| engine/core/diskcache | TestEvictCoalescesConcurrentRequests | Test | engine/core/diskcache/streaming_test.go:350 | A burst of commits requests many evictions at once: they must not run concurrently | open |  |  |
| engine/core/diskcache | TestFilenameStaysInsideDir | Test | engine/core/diskcache/safe_test.go:9 |  | open |  |  |
| engine/core/diskcache | TestImprovement03_StreamingCacheServesBeforeCommit | Test | engine/core/diskcache/improvements_decision_test.go:23 | ── #3 Streaming cache (serve-while-downloading) already implemented ── | open |  |  |
| engine/core/diskcache | TestPathHitRefreshesRecency | Test | engine/core/diskcache/streaming_test.go:320 | Path is how players that open the file themselves use the cache; a hit must count as a | open |  |  |
| engine/core/diskcache | TestStreamingPutWriter_BasicReadWrite | Test | engine/core/diskcache/streaming_test.go:15 |  | open |  |  |
| engine/core/diskcache | TestStreamingPutWriter_DiscardPropagatesError | Test | engine/core/diskcache/streaming_test.go:65 |  | open |  |  |
| engine/core/diskcache | TestStreamingPutWriter_GetStreaming | Test | engine/core/diskcache/streaming_test.go:157 |  | open |  |  |
| engine/core/diskcache | TestStreamingPutWriter_InFlightBlocksSecondPut | Test | engine/core/diskcache/streaming_test.go:176 |  | open |  |  |
| engine/core/diskcache | TestStreamingPutWriter_MultipleReaders | Test | engine/core/diskcache/streaming_test.go:95 |  | open |  |  |
| engine/core/diskcache | TestStreamingPutWriter_NewReaderAt | Test | engine/core/diskcache/streaming_test.go:127 |  | open |  |  |
| engine/core/diskcache | TestStreamingPutWriter_NewReaderIfActiveAfterCommit | Test | engine/core/diskcache/streaming_test.go:259 |  | open |  |  |
| engine/core/diskcache | TestStreamingReader_AbortUnblocksRead | Test | engine/core/diskcache/streaming_test.go:233 |  | open |  |  |
| engine/core/diskcache | TestStreamingReader_SeekPastWrittenBlocksUntilData | Test | engine/core/diskcache/streaming_test.go:198 |  | open |  |  |
| engine/core/drm | TestAnsweredChallengeIsWithdrawn | Test | engine/core/drm/web_session_test.go:193 |  | open |  |  |
| engine/core/drm | TestAuthCoordinatorCanceledChallengeDoesNotLeakReply | Test | engine/core/drm/auth_test.go:36 |  | open |  |  |
| engine/core/drm | TestAuthCoordinatorRejectsUnsolicitedAndDuplicateReplies | Test | engine/core/drm/auth_test.go:9 |  | open |  |  |
| engine/core/drm | TestAuthenticateForgetsCredentials | Test | engine/core/drm/login_hardening_test.go:39 | A finished sign-in must not leave the password where a later credentials request | open |  |  |
| engine/core/drm | TestAuthenticateRefusesWhilePausedAndCancelIsNotAFailure | Test | engine/core/drm/login_hardening_test.go:153 |  | open |  |  |
| engine/core/drm | TestBackstopRecoveredByTheNextProcess | Test | engine/core/drm/logout_test.go:509 |  | open |  |  |
| engine/core/drm | TestBackstopWrittenDuringCleanupIsNotLost | Test | engine/core/drm/logout_test.go:482 |  | open |  |  |
| engine/core/drm | TestCBCSEmptyAdamIDEndsTheSession | Test | engine/core/drm/cbcs_serve_fsm_test.go:82 |  | open |  |  |
| engine/core/drm | TestCBCSKeySwitchKeepsTheConnectionAndUsesEachKey | Test | engine/core/drm/cbcs_serve_fsm_test.go:64 |  | open |  |  |
| engine/core/drm | TestCBCSNeverPanicsOrHangsOnRandomBytes | Test | engine/core/drm/cbcs_serve_fsm_test.go:132 | Whatever bytes arrive, the automaton halts without panicking. | open |  |  |
| engine/core/drm | TestCBCSOpenKeyFailureEndsTheSession | Test | engine/core/drm/cbcs_serve_fsm_test.go:112 |  | open |  |  |
| engine/core/drm | TestCBCSOversizedSampleIsRefusedBeforeAllocating | Test | engine/core/drm/cbcs_serve_fsm_test.go:120 |  | open |  |  |
| engine/core/drm | TestCBCSTruncatedInputIsAnErrorNotACleanEnd | Test | engine/core/drm/cbcs_serve_fsm_test.go:91 | EOF is a clean end only at a record boundary: where the next adamID would start, or where the next | open |  |  |
| engine/core/drm | TestChallengeKeepsReplySentRightAfterAnnouncement | Test | engine/core/drm/crash_budget_test.go:59 |  | open |  |  |
| engine/core/drm | TestChallengesAreNumbered | Test | engine/core/drm/web_session_test.go:172 | Each announced challenge gets a new ID, so the client can tell a re-ask | open |  |  |
| engine/core/drm | TestClassifySignInError | Test | engine/core/drm/login_hardening_test.go:104 |  | open |  |  |
| engine/core/drm | TestClearSessionKeepsDeviceIdentity | Test | engine/core/drm/web_session_test.go:214 | A sign-out removes the account and keeps the device identity, as Apple's own | open |  |  |
| engine/core/drm | TestClearSessionLeavesNoLogoutMarker | Test | engine/core/drm/web_session_test.go:46 |  | open |  |  |
| engine/core/drm | TestCompletePendingLogoutFinishesAnInterruptedLogout | Test | engine/core/drm/web_session_test.go:61 | A logout interrupted after the marker was written is finished on the next start. | open |  |  |
| engine/core/drm | TestCompletePendingLogoutHonoursTheScope | Test | engine/core/drm/logout_test.go:170 |  | open |  |  |
| engine/core/drm | TestCompletePendingLogoutKeepsALiveSession | Test | engine/core/drm/web_session_test.go:78 |  | open |  |  |
| engine/core/drm | TestCorruptDeviceIDIsReplaced | Test | engine/core/drm/deviceid_test.go:50 |  | open |  |  |
| engine/core/drm | TestCrashBudgetCountsOnlyConsecutiveCrashes | Test | engine/core/drm/crash_budget_test.go:22 |  | open |  |  |
| engine/core/drm | TestDRMStateStrings | Test | engine/core/drm/manager_unit_test.go:823 | TestDRMStateStrings verifies that every state iota has a non-empty string | open |  |  |
| engine/core/drm | TestDirectorySyncFailureKeepsTheGateClosed | Test | engine/core/drm/logout_test.go:521 |  | open |  |  |
| engine/core/drm | TestEmitOrderNeverRegressesCapabilities | Test | engine/core/drm/crash_budget_test.go:88 | Concurrent emitters must deliver snapshots in state order: once any | open |  |  |
| engine/core/drm | TestEnterRejectsContextsFromAPreviousRun | Test | engine/core/drm/adamplay_backend_inflight_test.go:65 | A key context opened before a restart must not be used after it. | open |  | hint: tag-only; build: adamplay_backend |
| engine/core/drm | TestExistingSessionKeepsTheSharedID | Test | engine/core/drm/deviceid_test.go:42 | Apple ties a saved login to its device ID: an existing session keeps the | open |  |  |
| engine/core/drm | TestFailedDeleteKeepsTheRequest | Test | engine/core/drm/logout_test.go:198 |  | open |  |  |
| engine/core/drm | TestFailedReplayBlocksSignInUntilItSucceeds | Test | engine/core/drm/logout_test.go:380 |  | open |  |  |
| engine/core/drm | TestFailedSignOutWipeLeavesReplaying | Test | engine/core/drm/logout_test.go:552 |  | open |  |  |
| engine/core/drm | TestFairPlayReadyEventCarriesCapabilities | Test | engine/core/drm/crash_budget_test.go:74 | The snapshot announcing FairPlay-ready must already carry the capabilities; | open |  |  |
| engine/core/drm | TestForgetDeviceGivesANewDevice | Test | engine/core/drm/logout_test.go:153 |  | open |  |  |
| engine/core/drm | TestGateAndMarkerAreAtomicForSignIn | Test | engine/core/drm/logout_test.go:421 | The gate is closed and the request recorded as one step: a sign-in arriving in | open |  |  |
| engine/core/drm | TestInitialStatusIsStoppedNotUnknown | Test | engine/core/drm/web_session_test.go:114 |  | open |  |  |
| engine/core/drm | TestLoginDatabaseAloneIsNotASession | Test | engine/core/drm/web_session_test.go:37 |  | open |  |  |
| engine/core/drm | TestLogoutDuringVerificationCodeIsImmediateAndComplete | Test | engine/core/drm/logout_test.go:272 | Signing out while Apple waits for a code returns promptly and completely. | open |  |  |
| engine/core/drm | TestLogoutKeepsTheIDAndForgetDeviceRenewsIt | Test | engine/core/drm/deviceid_test.go:60 | Sign-out keeps the device ID, as Apple's own apps do (a legacy install keeps the | open |  |  |
| engine/core/drm | TestLogoutToleratesNilSink | Test | engine/core/drm/crash_budget_test.go:50 |  | open |  |  |
| engine/core/drm | TestLogoutWipesEvenWhenStopFails | Test | engine/core/drm/logout_test.go:312 |  | open |  |  |
| engine/core/drm | TestManagerAuthenticateForwardsCredentials | Test | engine/core/drm/manager_unit_test.go:340 | TestManagerAuthenticateForwardsCredentials verifies that Authenticate passes | open |  |  |
| engine/core/drm | TestManagerAuthenticateStopsRunningBackend | Test | engine/core/drm/manager_unit_test.go:313 | TestManagerAuthenticateStopsRunningBackend verifies that Authenticate calls | open |  |  |
| engine/core/drm | TestManagerBackendStartError | Test | engine/core/drm/manager_unit_test.go:292 | TestManagerBackendStartError verifies that a backend Start failure propagates | open |  |  |
| engine/core/drm | TestManagerCapabilitiesOnFairPlayReady | Test | engine/core/drm/manager_unit_test.go:441 | TestManagerCapabilitiesOnFairPlayReady verifies that capabilities (CBCS, ALAC, | open |  |  |
| engine/core/drm | TestManagerChallengeFieldClearedAfterLogin | Test | engine/core/drm/manager_unit_test.go:492 | TestManagerChallengeFieldClearedAfterLogin verifies that the Challenge field | open |  |  |
| engine/core/drm | TestManagerCrashTriggersRestart | Test | engine/core/drm/manager_unit_test.go:537 | TestManagerCrashTriggersRestart verifies that when the backend emits | open |  |  |
| engine/core/drm | TestManagerDisableHiRes | Test | engine/core/drm/manager_unit_test.go:855 | TestManagerDisableHiRes verifies the embedder opt-out: lossless capabilities | open |  |  |
| engine/core/drm | TestManagerErrNotAuthenticated | Test | engine/core/drm/manager_unit_test.go:877 |  | open |  |  |
| engine/core/drm | TestManagerInitialStateWithSession | Test | engine/core/drm/manager_unit_test.go:198 | TestManagerInitialStateWithSession verifies the startup-time session fix: | open |  |  |
| engine/core/drm | TestManagerInitialStateWithoutSession | Test | engine/core/drm/manager_unit_test.go:220 | TestManagerInitialStateWithoutSession verifies that without a session DB, | open |  |  |
| engine/core/drm | TestManagerIntentionalStopNoCrash | Test | engine/core/drm/manager_unit_test.go:655 | TestManagerIntentionalStopNoCrash verifies that when the backend emits | open |  |  |
| engine/core/drm | TestManagerLogoutResetsState | Test | engine/core/drm/manager_unit_test.go:366 | TestManagerLogoutResetsState verifies that after Logout, the DRMSnapshot | open |  |  |
| engine/core/drm | TestManagerMaxCrashRestarts | Test | engine/core/drm/manager_unit_test.go:588 | TestManagerMaxCrashRestarts verifies that after MaxCrashRestarts consecutive | open |  |  |
| engine/core/drm | TestManagerMergeEmitSession | Test | engine/core/drm/manager_unit_test.go:236 | TestManagerMergeEmitSession verifies that mergeAndEmit correctly propagates | open |  |  |
| engine/core/drm | TestManagerStateStringIsTotal | Test | engine/core/drm/manager_fsm_test.go:9 |  | open |  |  |
| engine/core/drm | TestManagerStatusThreadSafety | Test | engine/core/drm/manager_unit_test.go:403 | TestManagerStatusThreadSafety hammers Status() and mergeAndEmit concurrently | open |  |  |
| engine/core/drm | TestMarkerWriteFailureChangesNothing | Test | engine/core/drm/logout_test.go:247 |  | open |  |  |
| engine/core/drm | TestMergeClearsCapabilitiesWhenFairPlayFails | Test | engine/core/drm/merge_state_test.go:27 | A FairPlay session that is no longer ready must stop advertising playback capabilities. | open |  |  |
| engine/core/drm | TestMergeKeepsPendingChallengeAcrossUnrelatedUpdates | Test | engine/core/drm/merge_state_test.go:13 | An update that carries no authentication state must not erase a challenge the user is still | open |  |  |
| engine/core/drm | TestNewInstallGetsItsOwnStableDeviceID | Test | engine/core/drm/deviceid_test.go:23 |  | open |  |  |
| engine/core/drm | TestNoStartDuringSignOut | Test | engine/core/drm/logout_test.go:577 |  | open |  |  |
| engine/core/drm | TestNormalizeStorefrontID | Test | engine/core/drm/session_test.go:9 |  | open |  |  |
| engine/core/drm | TestNoteWebSessionAfterShutdownDoesNothing | Test | engine/core/drm/web_session_test.go:156 |  | open |  |  |
| engine/core/drm | TestOnlyOneSignInAtATime | Test | engine/core/drm/login_hardening_test.go:81 |  | open |  |  |
| engine/core/drm | TestParseStateFile | Test | engine/core/drm/manager_unit_test.go:689 | TestParseStateFile verifies that every state string written by main.c | open |  |  |
| engine/core/drm | TestQuiesceGivesUpOnAStuckCall | Test | engine/core/drm/adamplay_backend_inflight_test.go:54 |  | open |  | hint: tag-only; build: adamplay_backend |
| engine/core/drm | TestQuiesceWaitsForInFlightCalls | Test | engine/core/drm/adamplay_backend_inflight_test.go:12 | Stop must not tear the C library down under a call that is still inside it, and must | open |  | hint: tag-only; build: adamplay_backend |
| engine/core/drm | TestReadMusicToken_NoCache | Test | engine/core/drm/session_test.go:45 | TestReadMusicToken_NoCache guards against "optimizing" ReadMusicToken into a | open |  |  |
| engine/core/drm | TestSecondSignOutWaitsAndRunsItsOwnScope | Test | engine/core/drm/logout_test.go:450 |  | open |  |  |
| engine/core/drm | TestServeCBCSKeyOpenFailureEndsSession | Test | engine/core/drm/cbcs_serve_test.go:80 |  | open |  |  |
| engine/core/drm | TestServeCBCSKeySwitchKeepsConnection | Test | engine/core/drm/cbcs_serve_test.go:36 | A zero size switches keys on the SAME connection (wrapper main.c handle()); | open |  |  |
| engine/core/drm | TestSessionLock_EmptyDirIsNoop | Test | engine/core/drm/sessionlock_test.go:33 |  | open |  |  |
| engine/core/drm | TestSessionLock_Exclusive | Test | engine/core/drm/sessionlock_test.go:5 |  | open |  |  |
| engine/core/drm | TestSessionManagerClearResetsLastSuccess | Test | engine/core/drm/manager_unit_test.go:800 | TestSessionManagerClearResetsLastSuccess verifies that ClearSession resets | open |  |  |
| engine/core/drm | TestSessionManagerHasSession | Test | engine/core/drm/manager_unit_test.go:734 | TestSessionManagerHasSession verifies HasSession against various DB states. | open |  |  |
| engine/core/drm | TestSessionManagerRecordSuccess | Test | engine/core/drm/manager_unit_test.go:770 | TestSessionManagerRecordSuccess verifies that RecordSuccess + IsSessionValid | open |  |  |
| engine/core/drm | TestSetupErrors | Test | engine/core/drm/login_hardening_test.go:24 |  | open |  |  |
| engine/core/drm | TestSeveralRequestsMergeIntoOnePass | Test | engine/core/drm/logout_test.go:219 |  | open |  |  |
| engine/core/drm | TestShutdownIsAbsorbing | Test | engine/core/drm/manager_fsm_test.go:34 | Before shutdown the manager moves freely (Logout, for one, passes through shutting_down on its way | open |  |  |
| engine/core/drm | TestSignInPauseAfterRepeatedRejections | Test | engine/core/drm/login_hardening_test.go:126 |  | open |  |  |
| engine/core/drm | TestSignOutKeepsDeviceIdentity | Test | engine/core/drm/logout_test.go:131 |  | open |  |  |
| engine/core/drm | TestStaleMarkerIsConsumedBeforeSignIn | Test | engine/core/drm/logout_test.go:360 | A request left over from an earlier process is consumed before a sign-in starts, | open |  |  |
| engine/core/drm | TestStuckSignInTakesTheRestartPath | Test | engine/core/drm/logout_test.go:327 | A sign-in stuck in native code: sign-out leaves the request on disk and asks for | open |  |  |
| engine/core/drm | TestVerificationDigits | Test | engine/core/drm/login_hardening_test.go:9 |  | open |  |  |
| engine/core/drm | TestWebSessionDoesNotAnswerForARunningSignIn | Test | engine/core/drm/login_hardening_test.go:64 | The web player's token must not report "logged in" while a sign-in is running: an older | open |  |  |
| engine/core/drm | TestWebTokenIsReadButIsNotASession | Test | engine/core/drm/web_session_test.go:13 |  | open |  |  |
| engine/core/drm | TestWebTokenStartsTheBackendOnlyWhenSignedIn | Test | engine/core/drm/web_session_test.go:128 | A signed-out engine stays signed out while the page keeps sending its token; | open |  |  |
| engine/core/drm | TestWriteDurableLeavesNoTemp | Test | engine/core/drm/logout_test.go:234 |  | open |  |  |
| engine/core/e2e | TestE2E_LargePayload | Test | engine/core/e2e/e2e_test.go:130 |  | open |  |  |
| engine/core/e2e | TestE2E_MVSession | Test | engine/core/e2e/e2e_test.go:93 |  | open |  |  |
| engine/core/e2e | TestE2E_SongSession | Test | engine/core/e2e/e2e_test.go:81 |  | open |  |  |
| engine/core/e2e | TestE2E_TwoSessionsConcurrent | Test | engine/core/e2e/e2e_test.go:110 |  | open |  |  |
| engine/core/e2e | TestIntegration_AAC | Test | engine/core/e2e/integration_test.go:195 | TestIntegration_AAC streams an AAC track through the engine (CTR/Widevine path). | open |  |  |
| engine/core/e2e | TestIntegration_ALAC | Test | engine/core/e2e/integration_test.go:157 | TestIntegration_ALAC streams an ALAC track through the engine and records | open |  |  |
| engine/core/e2e | TestIntegration_Atmos | Test | engine/core/e2e/integration_test.go:229 | TestIntegration_Atmos streams an Atmos track (if AM_TEST_ATMOS_ID is set). | open |  |  |
| engine/core/e2e | TestIntegration_CancelMidStream | Test | engine/core/e2e/integration_test.go:333 | TestIntegration_CancelMidStream verifies that cancelling the context | open |  |  |
| engine/core/e2e | TestIntegration_ConcurrentSessions | Test | engine/core/e2e/integration_test.go:268 | TestIntegration_ConcurrentSessions opens N sessions simultaneously and | open |  |  |
| engine/core/e2e | TestIntegration_MV4K | Test | engine/core/e2e/mv_4k_integration_test.go:90 |  | open |  |  |
| engine/core/export | FuzzRenderTemplateContainment | Fuzz | engine/core/export/template_fuzz_test.go:13 | FuzzRenderTemplateContainment: catalog metadata must never move the default | open |  |  |
| engine/core/export | TestArtworkDownloadIsBoundedAndCancellable | Test | engine/core/export/hardening_test.go:65 |  | open |  |  |
| engine/core/export | TestArtworkURL_DefaultSize | Test | engine/core/export/export_test.go:271 |  | open |  |  |
| engine/core/export | TestArtworkURL_SubstitutesWidthAndHeight | Test | engine/core/export/export_test.go:261 |  | open |  |  |
| engine/core/export | TestCanTransitionTable | Test | engine/core/export/job_fsm_test.go:12 |  | open |  |  |
| engine/core/export | TestCheckToolExecutable | Test | engine/core/export/template_fuzz_test.go:62 |  | open |  |  |
| engine/core/export | TestController_CustomFloor | Test | engine/core/export/throttle_test.go:253 |  | open |  |  |
| engine/core/export | TestController_FloorClamp | Test | engine/core/export/throttle_test.go:139 |  | open |  |  |
| engine/core/export | TestController_FreshBaselineAfterIdle | Test | engine/core/export/throttle_test.go:199 | Throughput is per interval: a fast burst before playback went idle must | open |  |  |
| engine/core/export | TestController_NonPositiveNeedNeverIncreases | Test | engine/core/export/throttle_test.go:176 | Defensive: without a threshold the controller must never grow. | open |  |  |
| engine/core/export | TestController_StartStopRace | Test | engine/core/export/throttle_test.go:221 |  | open |  |  |
| engine/core/export | TestController_StartThenAIMD | Test | engine/core/export/throttle_test.go:89 |  | open |  |  |
| engine/core/export | TestController_StartThrottlesImmediately | Test | engine/core/export/throttle_test.go:241 |  | open |  |  |
| engine/core/export | TestController_UnlimitedWithoutPlayback | Test | engine/core/export/throttle_test.go:75 |  | open |  |  |
| engine/core/export | TestController_ZeroByteIntervalDecreases | Test | engine/core/export/throttle_test.go:163 | Playback active but idle for an interval (0 bytes) is no evidence of | open |  |  |
| engine/core/export | TestCopyFileFailureLeavesDestinationIntact | Test | engine/core/export/move_test.go:82 |  | open |  |  |
| engine/core/export | TestCopyIntoNewNeverReplaces | Test | engine/core/export/lifecycle_test.go:127 | The copy fallback (no atomic rename on this filesystem) claims the name too. | open |  | hint: build: !windows |
| engine/core/export | TestEnqueueRefusesOutputDirOutsideRoots | Test | engine/core/export/hardening_test.go:46 |  | open |  |  |
| engine/core/export | TestExportAudioQualifier | Test | engine/core/export/reuse_test.go:146 |  | open |  |  |
| engine/core/export | TestFFmpegEncoders | Test | engine/core/export/ffmpeg_probe_test.go:36 |  | open |  |  |
| engine/core/export | TestFFmpegVersion | Test | engine/core/export/ffmpeg_probe_test.go:23 |  | open |  |  |
| engine/core/export | TestFormatNumberOnlyAcceptsZeroPadding | Test | engine/core/export/hardening_test.go:54 |  | open |  |  |
| engine/core/export | TestIntegration_ExportCurrentTrackFromPlaybackTail | Test | engine/core/export/integration_test.go:148 | Acceptance gate: export of the track that is playing rides playback's tail, | open |  |  |
| engine/core/export | TestIntegration_ExportOtherTrackUsesPrivateSession | Test | engine/core/export/integration_test.go:214 | Private-session path: exporting a different track opens its own private | open |  |  |
| engine/core/export | TestIntegration_NetworkExportThrottledDuringPlayback | Test | engine/core/export/integration_test.go:272 | The export's network stream is actually throttled while playback streams: | open |  |  |
| engine/core/export | TestMoreRootsExtendConfinement | Test | engine/core/export/hardening_test.go:114 |  | open |  |  |
| engine/core/export | TestMoveNoClobber_NewFile | Test | engine/core/export/move_test.go:72 |  | open |  |  |
| engine/core/export | TestMoveNoClobber_OverwriteReplaces | Test | engine/core/export/move_test.go:60 |  | open |  |  |
| engine/core/export | TestMoveNoClobber_RenameGivesUpAfterTheAttemptBound | Test | engine/core/export/move_test.go:96 |  | open |  |  |
| engine/core/export | TestMoveNoClobber_RenamePicksFreeName | Test | engine/core/export/move_test.go:43 |  | open |  |  |
| engine/core/export | TestMoveNoClobber_SkipKeepsExisting | Test | engine/core/export/move_test.go:27 |  | open |  |  |
| engine/core/export | TestMoveNoReplaceNeverReplaces | Test | engine/core/export/lifecycle_test.go:102 |  | open |  | hint: build: !windows |
| engine/core/export | TestNormalizeOutputDirIsAlwaysAbsolute | Test | engine/core/export/hardening_test.go:99 |  | open |  |  |
| engine/core/export | TestOutputRootsConfineExports | Test | engine/core/export/hardening_test.go:14 |  | open |  |  |
| engine/core/export | TestOverwritePolicy_NonExistent | Test | engine/core/export/export_test.go:170 |  | open |  |  |
| engine/core/export | TestOverwritePolicy_OverwriteExisting | Test | engine/core/export/export_test.go:196 |  | open |  |  |
| engine/core/export | TestOverwritePolicy_RenameExisting | Test | engine/core/export/export_test.go:214 |  | open |  |  |
| engine/core/export | TestOverwritePolicy_SkipExisting | Test | engine/core/export/export_test.go:181 |  | open |  |  |
| engine/core/export | TestProbeFFmpegRefusesWhatExportsRefuse | Test | engine/core/export/ffmpeg_probe_test.go:92 |  | open |  |  |
| engine/core/export | TestProbeFFmpegReportsABrokenBinary | Test | engine/core/export/ffmpeg_probe_test.go:81 |  | open |  |  |
| engine/core/export | TestProbeFFmpegRunsTheBinary | Test | engine/core/export/ffmpeg_probe_test.go:64 |  | open |  |  |
| engine/core/export | TestQueue_CancelBetweenPopAndExecute | Test | engine/core/export/queue_test.go:155 | Cancel after the worker popped the job but before it executes: the queue no | open |  |  |
| engine/core/export | TestQueue_CancelQueuedRemovesImmediately | Test | engine/core/export/queue_test.go:125 |  | open |  |  |
| engine/core/export | TestQueue_CredentialsNotRetainedAndRetryUsesFresh | Test | engine/core/export/queue_test.go:210 |  | open |  |  |
| engine/core/export | TestQueue_PriorityOrderFIFOTies | Test | engine/core/export/queue_test.go:65 |  | open |  |  |
| engine/core/export | TestQueue_QueueIndexAndPrioritize | Test | engine/core/export/queue_test.go:89 |  | open |  |  |
| engine/core/export | TestQueue_RetryKeepsPriority | Test | engine/core/export/queue_test.go:192 |  | open |  |  |
| engine/core/export | TestRandomEventSequencesOnlyFollowTheRelation | Test | engine/core/export/job_fsm_test.go:65 | Whatever order racing goroutines call advance/fail in, the phase sequence a job passes through must be | open |  |  |
| engine/core/export | TestRenderTemplate_AlbumArtistFallback | Test | engine/core/export/export_test.go:70 |  | open |  |  |
| engine/core/export | TestRenderTemplate_AllVariables | Test | engine/core/export/export_test.go:38 |  | open |  |  |
| engine/core/export | TestRenderTemplate_AppendsExtWhenTitleContainsDot | Test | engine/core/export/template_test.go:8 |  | open |  |  |
| engine/core/export | TestRenderTemplate_DefaultTemplate | Test | engine/core/export/export_test.go:25 |  | open |  |  |
| engine/core/export | TestRenderTemplate_ExtAlreadyPresent | Test | engine/core/export/export_test.go:90 |  | open |  |  |
| engine/core/export | TestRenderTemplate_UnicodeArtist | Test | engine/core/export/export_test.go:156 |  | open |  |  |
| engine/core/export | TestRenderTemplate_UnknownVariable | Test | engine/core/export/export_test.go:80 |  | open |  |  |
| engine/core/export | TestReuse_CacheHitSkipsNetwork | Test | engine/core/export/reuse_test.go:165 |  | open |  |  |
| engine/core/export | TestReuse_CancelWhileTailBlocked | Test | engine/core/export/reuse_test.go:274 | A job cancelled while blocked on a stalled tail must return promptly and | open |  |  |
| engine/core/export | TestReuse_NilCacheUsesNetwork | Test | engine/core/export/reuse_test.go:237 |  | open |  |  |
| engine/core/export | TestReuse_TailFailureFallsBackCleanly | Test | engine/core/export/reuse_test.go:214 | A failed tail must not leave its partial bytes in front of the network copy. | open |  |  |
| engine/core/export | TestReuse_TailHitSkipsNetwork | Test | engine/core/export/reuse_test.go:192 |  | open |  |  |
| engine/core/export | TestReuse_VideoNeverConsultsAudioCache | Test | engine/core/export/reuse_test.go:253 |  | open |  |  |
| engine/core/export | TestSanitizePathComponent_ForbiddenChars | Test | engine/core/export/export_test.go:103 |  | open |  |  |
| engine/core/export | TestSanitizePathComponent_SafeCharsUnchanged | Test | engine/core/export/export_test.go:127 |  | open |  |  |
| engine/core/export | TestSanitizePathComponent_Unicode | Test | engine/core/export/export_test.go:138 |  | open |  |  |
| engine/core/export | TestSnapshot_LimitBps | Test | engine/core/export/throttle_test.go:333 |  | open |  |  |
| engine/core/export | TestStopCancelsRunningJob | Test | engine/core/export/queue_test.go:239 |  | open |  |  |
| engine/core/export | TestStopJoinsRunningWorkAndItsTool | Test | engine/core/export/lifecycle_test.go:65 | Stop cancels running work, which ends its tool, and waits for the work to finish. | open |  | hint: build: !windows |
| engine/core/export | TestTerminalStatesAreAbsorbing | Test | engine/core/export/job_fsm_test.go:36 |  | open |  |  |
| engine/core/export | TestThrottledWriter_Chunks | Test | engine/core/export/throttle_test.go:270 |  | open |  |  |
| engine/core/export | TestThrottledWriter_ContextCancel | Test | engine/core/export/throttle_test.go:310 |  | open |  |  |
| engine/core/export | TestThrottledWriter_RealLimiterPaces | Test | engine/core/export/throttle_test.go:322 | End to end against a real limiter: a finite limit actually slows writes. | open |  |  |
| engine/core/export | TestThrottledWriter_ShortWrite | Test | engine/core/export/throttle_test.go:298 |  | open |  |  |
| engine/core/export | TestToolCommandKillsAToolIgnoringTerm | Test | engine/core/export/lifecycle_test.go:45 | A tool that ignores SIGTERM is killed after the grace period. | open |  | hint: build: !windows |
| engine/core/export | TestToolCommandStopsOnCancel | Test | engine/core/export/lifecycle_test.go:29 | A cancelled job ends its tool at once (SIGTERM). | open |  | hint: build: !windows |
| engine/core/export | TestToolTrustRejectsGroupWritableDir | Test | engine/core/export/lifecycle_test.go:144 |  | open |  | hint: build: !windows |
| engine/core/export | TestValidToolPath | Test | engine/core/export/template_fuzz_test.go:43 |  | open |  |  |
| engine/core/export | TestValidToolPathWindowsForms | Test | engine/core/export/template_fuzz_test.go:28 | On Windows a path with '/' is as much a path as one with '\\', and a drive letter makes it absolute. | open |  |  |
| engine/core/export | TestWindowsSafeName | Test | engine/core/export/template_test.go:21 |  | open |  |  |
| engine/core/export | TestYearFromDate | Test | engine/core/export/export_test.go:238 |  | open |  |  |
| engine/core/fairplay | TestAutoInvalidateOnDecryptFailure_Contract | Test | engine/core/fairplay/license_cache_test.go:33 | TestAutoInvalidateOnDecryptFailure_Contract documents the expected behaviour: | open |  |  |
| engine/core/fairplay | TestCBCSIgnoresKeyTagsAfterSegmentOne | Test | engine/core/fairplay/cbcs_pipeline_test.go:305 | Upstream only uses the key tags on segments 0 and 1; a later tag must not be | open |  |  |
| engine/core/fairplay | TestCBCSPipelineDecryptsPrefetchAndContentKeys | Test | engine/core/fairplay/cbcs_pipeline_test.go:257 |  | open |  |  |
| engine/core/fairplay | TestCBCSSeekStartsMidTrackWithTheContentKey | Test | engine/core/fairplay/cbcs_pipeline_test.go:278 |  | open |  |  |
| engine/core/fairplay | TestCBCSSourceFromPastEnd | Test | engine/core/fairplay/cbcs_keys_test.go:97 |  | open |  |  |
| engine/core/fairplay | TestCBCSSource_CancelBeforeFirstAttempt | Test | engine/core/fairplay/cbcs_test.go:230 | TestCBCSSource_CancelBeforeFirstAttempt verifies that a pre-cancelled context | open |  |  |
| engine/core/fairplay | TestCBCSSource_CancelDuringRetryBackoff | Test | engine/core/fairplay/cbcs_test.go:195 | TestCBCSSource_CancelDuringRetryBackoff verifies that cancelling the context | open |  |  |
| engine/core/fairplay | TestCBCSSource_HTTP404IsError | Test | engine/core/fairplay/cbcs_test.go:260 | TestCBCSSource_HTTP404IsError verifies that a 404 response is treated as a | open |  |  |
| engine/core/fairplay | TestCBCSSource_RetryOnHTTPFailure | Test | engine/core/fairplay/cbcs_test.go:169 | TestCBCSSource_RetryOnHTTPFailure verifies that Stream retries up to 3 times | open |  |  |
| engine/core/fairplay | TestCBCSUnknownKeyFailsInsteadOfEmittingCiphertext | Test | engine/core/fairplay/cbcs_pipeline_test.go:323 | A key FairPlay cannot open must fail the stream, never pass ciphertext through. | open |  |  |
| engine/core/fairplay | TestDecryptStage_Integration | Test | engine/core/fairplay/fairplay_test.go:72 |  | open |  |  |
| engine/core/fairplay | TestDecryptorErrorPropagation | Test | engine/core/fairplay/license_cache_test.go:45 | TestDecryptorErrorPropagation checks that io.Reader error plumbing does not | open |  |  |
| engine/core/fairplay | TestEffectiveKeyURI | Test | engine/core/fairplay/cbcs_keys_test.go:11 |  | open |  |  |
| engine/core/fairplay | TestInvalidateKey_ClearsAndIsIdempotent | Test | engine/core/fairplay/license_cache_test.go:14 | TestInvalidateKey_ClearsAndIsIdempotent verifies the public InvalidateKey contract: | open |  |  |
| engine/core/fairplay | TestLicenseRequest_Fields | Test | engine/core/fairplay/fairplay_test.go:24 |  | open |  |  |
| engine/core/fairplay | TestNew_ReturnsProvider | Test | engine/core/fairplay/fairplay_test.go:17 |  | open |  |  |
| engine/core/fairplay | TestPatchAlacFragmentNormalisesTrackAndSequence | Test | engine/core/fairplay/cbcs_patch_test.go:79 | Apple's CDN varies TrackID and SampleDescriptionIndex between fragments, | open |  |  |
| engine/core/fairplay | TestPatchAlacFragmentShiftsDataOffsetsWhenTfdtGrows | Test | engine/core/fairplay/cbcs_patch_test.go:59 | Upgrading tfdt to 64-bit grows the moof by 4 bytes; every trun's data offset | open |  |  |
| engine/core/fairplay | TestPatchAlacFragmentSumsEveryTrun | Test | engine/core/fairplay/cbcs_patch_test.go:41 | ALAC moofs carry 11 truns (10×16 + 1×1 frames). The decode time must advance | open |  |  |
| engine/core/fairplay | TestPatchAlacFragmentWithoutMoofIsANoOp | Test | engine/core/fairplay/cbcs_patch_test.go:91 |  | open |  |  |
| engine/core/fairplay | TestPatchMoovDuration | Test | engine/core/fairplay/cbcs_patch_test.go:100 |  | open |  |  |
| engine/core/fairplay | TestRefreshIfNeeded_IdleKeepsInProcessPipe | Test | engine/core/fairplay/drmconn_test.go:46 |  | open |  |  |
| engine/core/fairplay | TestRefreshIfNeeded_IdleReconnectsSocketDialers | Test | engine/core/fairplay/drmconn_test.go:39 |  | open |  |  |
| engine/core/fairplay | TestSendFragKeyStartsWithFragmentZeroKey | Test | engine/core/fairplay/cbcs_keys_test.go:49 |  | open |  |  |
| engine/core/fairplay | TestSendKeyHandshakeBytes | Test | engine/core/fairplay/cbcs_keys_test.go:28 | A handshake on a fresh connection starts with the adamID length byte — | open |  |  |
| engine/core/fairplay | TestShouldEvictKey | Test | engine/core/fairplay/evict_test.go:11 |  | open |  |  |
| engine/core/fairplay | TestStallDetector_ProgressResetsTimer | Test | engine/core/fairplay/cbcs_test.go:35 | TestStallDetector_ProgressResetsTimer verifies that reads of ≥256 bytes | open |  |  |
| engine/core/fairplay | TestStallDetector_SmallReadsDoNotReset | Test | engine/core/fairplay/cbcs_test.go:123 | TestStallDetector_SmallReadsDoNotReset verifies that reads below the 256-byte | open |  |  |
| engine/core/fairplay | TestStallDetector_TimerFires | Test | engine/core/fairplay/cbcs_test.go:61 | TestStallDetector_TimerFires verifies that the stall timer fires and cancels | open |  |  |
| engine/core/fairplay | TestStallDetector_TimerNotStoppedOnEOF | Test | engine/core/fairplay/cbcs_test.go:90 | TestStallDetector_TimerNotStoppedOnEOF verifies the documented behavior: | open |  |  |
| engine/core/fairplay | TestUpstreamKeyURIs | Test | engine/core/fairplay/cbcs_keys_test.go:77 | Like upstream, only the keys on segments 0 and 1 are used; later tags are ignored. | open |  |  |
| engine/core/fairplay | TestWarmCBCSKeyOpensOnlyTrackKeys | Test | engine/core/fairplay/cbcs_patch_test.go:120 | WarmCBCSKey opens the track's key ahead of playback; the shared prefetch key | open |  |  |
| engine/core/ffmpeg | TestParseSOFABlobAcceptsWellFormed | Test | engine/core/ffmpeg/sofa_blob_test.go:39 |  | open |  |  |
| engine/core/ffmpeg | TestParseSOFABlobRejectsHostileDimensions | Test | engine/core/ffmpeg/sofa_blob_test.go:17 |  | open |  |  |
| engine/core/hls | BenchmarkOpenMaster | Benchmark | engine/core/hls/hls_test.go:423 |  | open |  |  |
| engine/core/hls | BenchmarkOpenMedia | Benchmark | engine/core/hls/hls_test.go:438 |  | open |  |  |
| engine/core/hls | FuzzParseMaster | Fuzz | engine/core/hls/hls_fuzz_test.go:16 |  | open |  |  |
| engine/core/hls | FuzzParseMedia | Fuzz | engine/core/hls/hls_fuzz_test.go:8 |  | open |  |  |
| engine/core/hls | TestCPCSummary | Test | engine/core/hls/hdcp_test.go:61 |  | open |  |  |
| engine/core/hls | TestFilterStreamingKeyDelivery_KeepsStreamingKeyDelivery | Test | engine/core/hls/hls_test.go:378 |  | open |  |  |
| engine/core/hls | TestFilterStreamingKeyDelivery_NoKeysPassthrough | Test | engine/core/hls/hls_test.go:408 |  | open |  |  |
| engine/core/hls | TestFilterStreamingKeyDelivery_StripsNonStreamingKeyDelivery | Test | engine/core/hls/hls_test.go:391 |  | open |  |  |
| engine/core/hls | TestMasterVariantFor | Test | engine/core/hls/keyinfo_test.go:54 |  | open |  |  |
| engine/core/hls | TestOpenMaster_AudioVariants | Test | engine/core/hls/hls_test.go:32 |  | open |  |  |
| engine/core/hls | TestOpenMaster_MediaPlaylistFallback | Test | engine/core/hls/hls_test.go:90 |  | open |  |  |
| engine/core/hls | TestOpenMaster_RelativeURLs | Test | engine/core/hls/hls_test.go:73 |  | open |  |  |
| engine/core/hls | TestOpenMaster_VideoWithAlts | Test | engine/core/hls/hls_test.go:52 |  | open |  |  |
| engine/core/hls | TestOpenMediaCBCS_ALACByterange | Test | engine/core/hls/hls_test.go:307 |  | open |  |  |
| engine/core/hls | TestOpenMediaCBCS_FileURLAbsolute | Test | engine/core/hls/hls_test.go:340 |  | open |  |  |
| engine/core/hls | TestOpenMediaCBCS_FiltersMixedKeys | Test | engine/core/hls/hls_test.go:356 |  | open |  |  |
| engine/core/hls | TestOpenMedia_AllURLs | Test | engine/core/hls/hls_test.go:146 |  | open |  |  |
| engine/core/hls | TestOpenMedia_Encrypted | Test | engine/core/hls/hls_test.go:107 |  | open |  |  |
| engine/core/hls | TestOpenMedia_Unencrypted | Test | engine/core/hls/hls_test.go:131 |  | open |  |  |
| engine/core/hls | TestParseMasterKeepsAllowedCPC | Test | engine/core/hls/hdcp_test.go:35 | ALLOWED-CPC names the key systems (and their security levels) that may play a variant. The m3u8 library does not | open |  |  |
| engine/core/hls | TestParseMasterKeepsHDCPLevel | Test | engine/core/hls/hdcp_test.go:10 | A variant's HDCP-LEVEL says what output protection it demands, which is what separates a tier a software client may | open |  |  |
| engine/core/hls | TestParseMediaRecordsKeyInfo | Test | engine/core/hls/keyinfo_test.go:22 | The key attributes are kept for diagnostics: they show which key system a playlist declares, and a key that changes | open |  |  |
| engine/core/hls | TestSelectAudioVariant_EmptyAlternatives | Test | engine/core/hls/hls_test.go:239 |  | open |  |  |
| engine/core/hls | TestSelectAudioVariant_FirstPriority | Test | engine/core/hls/hls_test.go:194 |  | open |  |  |
| engine/core/hls | TestSelectAudioVariant_NoMatch | Test | engine/core/hls/hls_test.go:224 |  | open |  |  |
| engine/core/hls | TestSelectAudioVariant_RankWins | Test | engine/core/hls/hls_test.go:209 |  | open |  |  |
| engine/core/hls | TestSelectByCodec_Match | Test | engine/core/hls/hls_test.go:167 |  | open |  |  |
| engine/core/hls | TestSelectByCodec_NoMatch | Test | engine/core/hls/hls_test.go:182 |  | open |  |  |
| engine/core/hls | TestSelectVideoVariantWithCodec_1080_PrefersH264 | Test | engine/core/hls/hls_test.go:268 |  | open |  |  |
| engine/core/hls | TestSelectVideoVariantWithCodec_4K_HEVC | Test | engine/core/hls/hls_test.go:247 |  | open |  |  |
| engine/core/hls | TestSelectVideoVariantWithCodec_AboveCeiling_DoesNotPickLowerHEVC | Test | engine/core/hls/hls_test.go:456 | A request above the H.264 ceiling must only be answered by an HEVC variant | open |  |  |
| engine/core/hls | TestSelectVideoVariantWithCodec_NoCodecsAttribute | Test | engine/core/hls/hls_test.go:472 |  | open |  |  |
| engine/core/hls | TestURLsFromPastEndReportsLastSegmentsStart | Test | engine/core/hls/hls_fuzz_test.go:25 |  | open |  |  |
| engine/core/hls | TestVariantHeight | Test | engine/core/hls/fallback_test.go:39 |  | open |  |  |
| engine/core/hls | TestVideoFallback | Test | engine/core/hls/fallback_test.go:5 |  | open |  |  |
| engine/core/hls | TestVideoHeights_Includes4K | Test | engine/core/hls/hls_test.go:287 |  | open |  |  |
| engine/core/library | TestFetchPlaylistTracks_FollowsPages | Test | engine/core/library/library_test.go:208 |  | open |  |  |
| engine/core/library | TestFetchPlaylistTracks_RepeatedCursorTerminates | Test | engine/core/library/library_test.go:190 |  | open |  |  |
| engine/core/library | TestKeyCreationIsExclusive | Test | engine/core/library/library_test.go:136 |  | open |  |  |
| engine/core/library | TestKeyIsNotRegeneratedOnReadFailure | Test | engine/core/library/library_test.go:105 | A key file that is unreadable for any reason other than "absent" must not be replaced: | open |  |  |
| engine/core/library | TestLoadIgnoresNewerCacheFormat | Test | engine/core/library/library_test.go:173 | A dump written by a newer layout is ignored instead of half-loaded. | open |  |  |
| engine/core/library | TestLoadRejectsTamperedCache | Test | engine/core/library/library_test.go:86 |  | open |  |  |
| engine/core/library | TestPersistenceRoundTrip | Test | engine/core/library/library_test.go:31 | Album ordering, the albums table and the sync revision must survive a | open |  |  |
| engine/core/library | TestStoreWithoutDatabaseDoesNotPanic | Test | engine/core/library/library_test.go:159 | A store whose database failed to open must degrade to "empty", never panic. | open |  |  |
| engine/core/media | TestReconcileDurationMs | Test | engine/core/media/duration_test.go:5 |  | open |  |  |
| engine/core/pipeline | BenchmarkRun1MB | Benchmark | engine/core/pipeline/pipeline_test.go:290 |  | open |  |  |
| engine/core/pipeline | BenchmarkRunNoStages | Benchmark | engine/core/pipeline/pipeline_test.go:248 |  | open |  |  |
| engine/core/pipeline | BenchmarkRunOneStage | Benchmark | engine/core/pipeline/pipeline_test.go:260 |  | open |  |  |
| engine/core/pipeline | BenchmarkRunThreeStages | Benchmark | engine/core/pipeline/pipeline_test.go:275 |  | open |  |  |
| engine/core/pipeline | TestRunReleasesSourceWhenStageStopsEarly | Test | engine/core/pipeline/runchain_test.go:30 |  | open |  |  |
| engine/core/pipeline | TestRunTurnsPanicsIntoErrors | Test | engine/core/pipeline/panic_test.go:34 | A malformed fragment that makes a parser panic must fail that one stream, | open |  |  |
| engine/core/pipeline | TestRun_ContextCancel | Test | engine/core/pipeline/pipeline_test.go:153 |  | open |  |  |
| engine/core/pipeline | TestRun_DecryptStage | Test | engine/core/pipeline/pipeline_test.go:216 |  | open |  |  |
| engine/core/pipeline | TestRun_LargePayload | Test | engine/core/pipeline/pipeline_test.go:193 |  | open |  |  |
| engine/core/pipeline | TestRun_OneStage | Test | engine/core/pipeline/pipeline_test.go:106 |  | open |  |  |
| engine/core/pipeline | TestRun_SourceError | Test | engine/core/pipeline/pipeline_test.go:165 |  | open |  |  |
| engine/core/pipeline | TestRun_StageError | Test | engine/core/pipeline/pipeline_test.go:179 |  | open |  |  |
| engine/core/pipeline | TestRun_ThreeStages | Test | engine/core/pipeline/pipeline_test.go:121 |  | open |  |  |
| engine/core/pipeline | TestRun_ZeroStages | Test | engine/core/pipeline/pipeline_test.go:93 |  | open |  |  |
| engine/core/playback | BenchmarkManagerOpen | Benchmark | engine/core/playback/playback_test.go:325 |  | open |  |  |
| engine/core/playback | BenchmarkManagerStream | Benchmark | engine/core/playback/playback_test.go:336 |  | open |  |  |
| engine/core/playback | TestBackgroundStream_NotStreaming | Test | engine/core/playback/stream_class_test.go:14 |  | open |  |  |
| engine/core/playback | TestForegroundStats_BytesMonotonicAcrossStreams | Test | engine/core/playback/stream_class_test.go:72 |  | open |  |  |
| engine/core/playback | TestForegroundStats_DuringAndAfter | Test | engine/core/playback/stream_class_test.go:43 |  | open |  |  |
| engine/core/playback | TestForegroundStats_UnwindsOnError | Test | engine/core/playback/stream_class_test.go:92 |  | open |  |  |
| engine/core/playback | TestForegroundStats_VideoNeed | Test | engine/core/playback/stream_class_test.go:104 |  | open |  |  |
| engine/core/playback | TestForegroundStream_PreservesHeaderWriter | Test | engine/core/playback/stream_class_test.go:128 |  | open |  |  |
| engine/core/playback | TestGetSession_Found | Test | engine/core/playback/playback_test.go:195 |  | open |  |  |
| engine/core/playback | TestGetSession_NotFound | Test | engine/core/playback/playback_test.go:205 |  | open |  |  |
| engine/core/playback | TestIsStreaming_ConcurrentStreamsBalance | Test | engine/core/playback/streaming_signal_test.go:111 | Concurrent streams must nest correctly and return to exactly zero. | open |  |  |
| engine/core/playback | TestIsStreaming_FalseWhenIdle | Test | engine/core/playback/streaming_signal_test.go:22 |  | open |  |  |
| engine/core/playback | TestIsStreaming_TrueDuringStream | Test | engine/core/playback/streaming_signal_test.go:47 |  | open |  |  |
| engine/core/playback | TestIsStreaming_UnwindsOnStreamError | Test | engine/core/playback/streaming_signal_test.go:83 | The decrement is deferred, so it must run even when the stream errors — the | open |  |  |
| engine/core/playback | TestIsStreaming_UnwindsOnUnknownSession | Test | engine/core/playback/streaming_signal_test.go:99 | A lookup failure returns before the counter is touched at all. | open |  |  |
| engine/core/playback | TestLookupExpiry_CleansIndexes | Test | engine/core/playback/lifecycle_test.go:28 |  | open |  |  |
| engine/core/playback | TestLookupSlidesExpiry | Test | engine/core/playback/release_hook_test.go:84 | A session that is in use must not expire at a fixed deadline in the middle of a listen. | open |  |  |
| engine/core/playback | TestOpenPrivate_DoesNotReusePlaybackSession | Test | engine/core/playback/private_test.go:12 |  | open |  |  |
| engine/core/playback | TestOpenPrivate_NotIndexed | Test | engine/core/playback/private_test.go:35 |  | open |  |  |
| engine/core/playback | TestOpenPrivate_ReleaseLeavesPlaybackSession | Test | engine/core/playback/private_test.go:55 |  | open |  |  |
| engine/core/playback | TestOpenPrivate_TwoOpensAreIndependent | Test | engine/core/playback/private_test.go:73 |  | open |  |  |
| engine/core/playback | TestOpenReportsStreamDuration | Test | engine/core/playback/duration_test.go:12 | A session reports the length its stream declares when that differs from the catalog's by more than the tolerance. | open |  |  |
| engine/core/playback | TestOpenTracks_FailureCancelsTheOther | Test | engine/core/playback/opentracks_test.go:42 |  | open |  |  |
| engine/core/playback | TestOpenTracks_OpensConcurrentlyInOrder | Test | engine/core/playback/opentracks_test.go:13 |  | open |  |  |
| engine/core/playback | TestOpenTracks_SingleTrackAndNone | Test | engine/core/playback/opentracks_test.go:64 |  | open |  |  |
| engine/core/playback | TestOpenUsesLongestStreamDuration | Test | engine/core/playback/duration_test.go:47 | A music video has an audio and a video stream; the longer declared length is the one the player runs to. | open |  |  |
| engine/core/playback | TestOpenUsesTheOpenedVideoCodecString | Test | engine/core/playback/duration_test.go:71 | A video that fell back to a lower variant advertises that variant's codec string, not the one it was planned with. | open |  |  |
| engine/core/playback | TestOpen_AudioStreamURL | Test | engine/core/playback/playback_test.go:156 |  | open |  |  |
| engine/core/playback | TestOpen_Concurrent | Test | engine/core/playback/playback_test.go:289 |  | open |  |  |
| engine/core/playback | TestOpen_ConcurrentDeduplication | Test | engine/core/playback/manager_resume_test.go:163 |  | open |  |  |
| engine/core/playback | TestOpen_DifferentCapabilitiesProduceSeparateSessions | Test | engine/core/playback/manager_resume_test.go:140 |  | open |  |  |
| engine/core/playback | TestOpen_LeaderPanicDoesNotWedgeAsset | Test | engine/core/playback/open_panic_test.go:26 | A provider panic inside the singleflight leader must not leave the in-flight entry | open |  |  |
| engine/core/playback | TestOpen_LyricsCapability | Test | engine/core/playback/playback_test.go:314 |  | open |  |  |
| engine/core/playback | TestOpen_NoVideoCapability | Test | engine/core/playback/playback_test.go:144 |  | open |  |  |
| engine/core/playback | TestOpen_ProviderError | Test | engine/core/playback/playback_test.go:168 |  | open |  |  |
| engine/core/playback | TestOpen_RespectsExpiry | Test | engine/core/playback/manager_resume_test.go:89 |  | open |  |  |
| engine/core/playback | TestOpen_ReusesExistingSession | Test | engine/core/playback/manager_resume_test.go:62 |  | open |  |  |
| engine/core/playback | TestOpen_SetsAudioCapability | Test | engine/core/playback/playback_test.go:117 |  | open |  |  |
| engine/core/playback | TestOpen_SetsVideoCapability | Test | engine/core/playback/playback_test.go:129 |  | open |  |  |
| engine/core/playback | TestOpen_Song | Test | engine/core/playback/playback_test.go:102 |  | open |  |  |
| engine/core/playback | TestOpen_TrackOpenError | Test | engine/core/playback/playback_test.go:178 |  | open |  |  |
| engine/core/playback | TestOpen_WaiterSurvivesCancelledLeader | Test | engine/core/playback/lifecycle_test.go:59 |  | open |  |  |
| engine/core/playback | TestReleaseHookMayCallBackIntoTheManager | Test | engine/core/playback/release_hook_test.go:67 | The hook may call back into the manager: it must not run under the manager's lock. | open |  |  |
| engine/core/playback | TestReleaseHookSeesEveryRemovalPath | Test | engine/core/playback/release_hook_test.go:24 | Whoever owns per-session resources (producers, scratch files) must hear about a session | open |  |  |
| engine/core/playback | TestRelease_ClearsAssetIndex | Test | engine/core/playback/manager_resume_test.go:118 |  | open |  |  |
| engine/core/playback | TestRelease_Idempotent | Test | engine/core/playback/playback_test.go:281 |  | open |  |  |
| engine/core/playback | TestRelease_RemovesSession | Test | engine/core/playback/playback_test.go:261 |  | open |  |  |
| engine/core/playback | TestRelease_StreamFails | Test | engine/core/playback/playback_test.go:271 |  | open |  |  |
| engine/core/playback | TestSession_FormatFieldsPropagated | Test | engine/core/playback/format_fields_test.go:11 |  | open |  |  |
| engine/core/playback | TestSession_FormatFields_SecondTrackDoesNotOverwrite | Test | engine/core/playback/format_fields_test.go:37 |  | open |  |  |
| engine/core/playback | TestStream_CorrectKind | Test | engine/core/playback/playback_test.go:245 |  | open |  |  |
| engine/core/playback | TestStream_UnknownKind | Test | engine/core/playback/playback_test.go:235 |  | open |  |  |
| engine/core/playback | TestStream_UnknownSession | Test | engine/core/playback/playback_test.go:226 |  | open |  |  |
| engine/core/playback | TestStream_WritesBytes | Test | engine/core/playback/playback_test.go:213 |  | open |  |  |
| engine/core/playback | TestSweepExpired_CleansEveryIndex | Test | engine/core/playback/lifecycle_test.go:12 |  | open |  |  |
| engine/core/prefetch | TestCheckJobDone_DoesNotPruneIncompleteJob | Test | engine/core/prefetch/prefetch_security_test.go:43 |  | open |  |  |
| engine/core/prefetch | TestCheckJobDone_PrunesCompletedJob | Test | engine/core/prefetch/prefetch_security_test.go:12 |  | open |  |  |
| engine/core/prefetch | TestClassifyErrorIgnoresDigitsInIDs | Test | engine/core/prefetch/session_ownership_test.go:115 |  | open |  |  |
| engine/core/prefetch | TestPrefetchNeverReleasesPlaybackSession | Test | engine/core/prefetch/session_ownership_test.go:41 | Prefetch of a track playback already opened must not capture (and later | open |  |  |
| engine/core/prefetch | TestQueueDepthBoundedAndJobsAccounted | Test | engine/core/prefetch/session_ownership_test.go:78 |  | open |  |  |
| engine/core/prefetch | TestRewarmIsBoundedAndCancellable | Test | engine/core/prefetch/lifecycle_test.go:92 | A burst of expired or mismatched claims must not turn into a burst of re-opens, and a | open |  |  |
| engine/core/prefetch | TestRewarmKeepsLosslessTier | Test | engine/core/prefetch/session_ownership_test.go:69 |  | open |  |  |
| engine/core/prefetch | TestStopCancelsRunningJobsAndWorkers | Test | engine/core/prefetch/lifecycle_test.go:48 | Stop must end running jobs (their sessions are opened under the scheduler's context) | open |  |  |
| engine/core/prefetch | TestTakePreWarmed_ExpiredReturnsNotFound | Test | engine/core/prefetch/prefetch_security_test.go:77 |  | open |  |  |
| engine/core/prefetch | TestTakePreWarmed_MissingReturnsNotFound | Test | engine/core/prefetch/prefetch_security_test.go:164 |  | open |  |  |
| engine/core/prefetch | TestTakePreWarmed_QualityMismatchRejected | Test | engine/core/prefetch/prefetch_security_test.go:130 | A session pre-warmed at one quality tier must not be handed to a request for | open |  |  |
| engine/core/prefetch | TestTakePreWarmed_ValidReturnsSession | Test | engine/core/prefetch/prefetch_security_test.go:100 |  | open |  |  |
| engine/core/prefetch | TestWorkQueueCloseWakesBlockedPop | Test | engine/core/prefetch/lifecycle_test.go:74 |  | open |  |  |
| engine/core/prefetch | TestWorkQueueEvictsLowestScore | Test | engine/core/prefetch/prefetch_queue_test.go:17 |  | open |  |  |
| engine/core/prefetch | TestWorkQueuePushAfterCloseReturnsItem | Test | engine/core/prefetch/prefetch_queue_test.go:5 |  | open |  |  |
| engine/core/vlc | TestCallbackMediaTellsDataEndFromReadFailure | Test | engine/core/vlc/callbacks_eof_test.go:18 | libvlc reaching its end only means the track's data ended when the source said so with a clean EOF. A failed read | open |  | hint: build: cgo |
| engine/core/vlc | TestLoadSourcePlaysFromCallbacks | Test | engine/core/vlc/callbacks_test.go:62 |  | open |  |  |
| engine/core/vlc | TestLoadSourceReplacesPrevious | Test | engine/core/vlc/callbacks_test.go:102 |  | open |  |  |
| engine/core/vlc | TestStopUnblocksPendingRead | Test | engine/core/vlc/callbacks_test.go:82 |  | open |  |  |
| engine/core/vlc | TestVLCSyncStutter | Test | engine/core/vlc/sync_stutter_test.go:41 | TestVLCSyncStutter simulates the continuous 100ms SetTime drift-correction | open |  |  |
| engine/internal/appdir | TestFreshInstallJustReturnsTheNewDirectory | Test | engine/internal/appdir/appdir_test.go:39 |  | open |  |  |
| engine/internal/appdir | TestLegacyConfigDirectoriesAreMergedIntoTheNewOne | Test | engine/internal/appdir/appdir_test.go:49 |  | open |  |  |
| engine/internal/appdir | TestMergeNeverOverwritesAndKeepsWhatItCannotMove | Test | engine/internal/appdir/appdir_test.go:74 |  | open |  |  |
| engine/internal/appdir | TestMergeRecursesIntoDirectoriesPresentOnBothSides | Test | engine/internal/appdir/appdir_test.go:92 |  | open |  |  |
| engine/internal/appdir | TestMoveInto | Test | engine/internal/appdir/appdir_test.go:113 |  | open |  |  |
| engine/internal/appdir | TestResultIsCachedAndStable | Test | engine/internal/appdir/appdir_test.go:106 |  | open |  |  |
| engine/internal/m3u8safe | TestDecodeFromMalformedMapDoesNotPanic | Test | engine/internal/m3u8safe/m3u8safe_test.go:8 |  | open |  |  |
| engine/internal/m3u8safe | TestDecodeFromValid | Test | engine/internal/m3u8safe/m3u8safe_test.go:15 |  | open |  |  |
| engine/internal/pq | TestCloseWakesAndDrains | Test | engine/internal/pq/pq_test.go:153 |  | open |  |  |
| engine/internal/pq | TestConcurrentProducersConsumers | Test | engine/internal/pq/pq_test.go:177 |  | open |  |  |
| engine/internal/pq | TestDuplicatePushRejected | Test | engine/internal/pq/pq_test.go:52 |  | open |  |  |
| engine/internal/pq | TestFIFOManyEqual | Test | engine/internal/pq/pq_test.go:39 |  | open |  |  |
| engine/internal/pq | TestPopBlocksUntilPush | Test | engine/internal/pq/pq_test.go:133 |  | open |  |  |
| engine/internal/pq | TestPriorityThenFIFO | Test | engine/internal/pq/pq_test.go:25 |  | open |  |  |
| engine/internal/pq | TestRemoveQueuedAndPopped | Test | engine/internal/pq/pq_test.go:90 |  | open |  |  |
| engine/internal/pq | TestSnapshotSorted | Test | engine/internal/pq/pq_test.go:110 |  | open |  |  |
| engine/internal/pq | TestUpdateKeepsSequence | Test | engine/internal/pq/pq_test.go:79 | Raising then lowering keeps the original sequence for tie-breaking. | open |  |  |
| engine/internal/pq | TestUpdateQueuedAndPopped | Test | engine/internal/pq/pq_test.go:59 |  | open |  |  |
| engine/internal/ring | TestBuffer_ConcurrentSafe | Test | engine/internal/ring/ring_test.go:75 |  | open |  |  |
| engine/internal/ring | TestBuffer_EmptySnapshot | Test | engine/internal/ring/ring_test.go:10 |  | open |  |  |
| engine/internal/ring | TestBuffer_EmptyStats | Test | engine/internal/ring/ring_test.go:67 |  | open |  |  |
| engine/internal/ring | TestBuffer_RecordAndSnapshot | Test | engine/internal/ring/ring_test.go:17 |  | open |  |  |
| engine/internal/ring | TestBuffer_Stats | Test | engine/internal/ring/ring_test.go:51 |  | open |  |  |
| engine/internal/ring | TestBuffer_Wraps | Test | engine/internal/ring/ring_test.go:33 |  | open |  |  |
| engine/utils/aacstream | BenchmarkImprovement07_PerFragmentLogging | Benchmark | engine/utils/aacstream/improvements_decision_test.go:159 | ── #7 Per-fragment debug logging overhead ── | open |  |  |
| engine/utils/aacstream | FuzzMVLiveIndex | Fuzz | engine/utils/aacstream/mvindex_fuzz_test.go:19 | FuzzMVLiveIndex feeds arbitrary bytes (as FFmpeg output would arrive, split | open |  |  |
| engine/utils/aacstream | TestAfterRequestAcceptsValidResponse | Test | engine/utils/aacstream/ckc_test.go:31 |  | open |  |  |
| engine/utils/aacstream | TestAfterRequestMarksARefusedLicence | Test | engine/utils/aacstream/aacstream_test.go:61 | A refused licence is reported with a sentinel so callers can tell a refusal from a request that failed in transit, | open |  |  |
| engine/utils/aacstream | TestAfterRequestRejectsErrorCode | Test | engine/utils/aacstream/ckc_test.go:13 |  | open |  |  |
| engine/utils/aacstream | TestAutoInvalidateOnDecryptFailure | Test | engine/utils/aacstream/key_cache_test.go:87 | TestAutoInvalidateOnDecryptFailure simulates the fairplayDecryptor.Decrypt path: | open |  |  |
| engine/utils/aacstream | TestBeforeRequestSendsTrackParams | Test | engine/utils/aacstream/license_request_test.go:14 |  | open |  |  |
| engine/utils/aacstream | TestBeforeRequestWithoutParamsErrors | Test | engine/utils/aacstream/license_request_test.go:31 |  | open |  |  |
| engine/utils/aacstream | TestCacheKeyFor_Deterministic | Test | engine/utils/aacstream/key_cache_test.go:12 |  | open |  |  |
| engine/utils/aacstream | TestCacheKeyFor_Distinct | Test | engine/utils/aacstream/key_cache_test.go:20 |  | open |  |  |
| engine/utils/aacstream | TestDownloadMVSegmentsStreaming_NextSegmentRequestedWhileDraining | Test | engine/utils/aacstream/mvlookahead_test.go:33 | While segment 1 is still draining, segment 2's request must already be open, so the | open |  |  |
| engine/utils/aacstream | TestDownloadMVSegmentsStreaming_cancelPropagates | Test | engine/utils/aacstream/streaming_test.go:91 | TestDownloadMVSegmentsStreaming_cancelPropagates confirms that a cancelled | open |  |  |
| engine/utils/aacstream | TestDownloadMVSegmentsStreaming_empty | Test | engine/utils/aacstream/streaming_test.go:62 | TestDownloadMVSegmentsStreaming_empty confirms no error and no writes for an | open |  |  |
| engine/utils/aacstream | TestDownloadMVSegmentsStreaming_orderAndContent | Test | engine/utils/aacstream/streaming_test.go:15 | TestDownloadMVSegmentsStreaming_orderAndContent verifies that segments arrive | open |  |  |
| engine/utils/aacstream | TestDownloadMVSegmentsStreaming_single | Test | engine/utils/aacstream/streaming_test.go:74 | TestDownloadMVSegmentsStreaming_single exercises the code path where only | open |  |  |
| engine/utils/aacstream | TestFetchSegmentRejects200ForRange | Test | engine/utils/aacstream/segment_fetch_test.go:27 | A CDN that ignores Range returns the whole file with 200; that must not be | open |  |  |
| engine/utils/aacstream | TestGetPSSHPreservesPaddedAndUnpaddedKID | Test | engine/utils/aacstream/aacstream_test.go:16 |  | open |  |  |
| engine/utils/aacstream | TestGetPSSHRejectsInvalidKIDLength | Test | engine/utils/aacstream/aacstream_test.go:52 |  | open |  |  |
| engine/utils/aacstream | TestHelperDoesNothing | Test | engine/utils/aacstream/lazyinit_test.go:31 |  | open |  |  |
| engine/utils/aacstream | TestHoldBackgroundIsBoundedAndNests | Test | engine/utils/aacstream/priority_test.go:52 |  | open |  |  |
| engine/utils/aacstream | TestHoldBackgroundParksBackgroundButNotPriority | Test | engine/utils/aacstream/priority_test.go:20 |  | open |  |  |
| engine/utils/aacstream | TestImportHasNoFilesystemSideEffects | Test | engine/utils/aacstream/lazyinit_test.go:13 | Importing the package must not create directories or read the user's files. The | open |  |  |
| engine/utils/aacstream | TestImprovement01_StreamsSeg0BeforeLaterSegmentsFinish | Test | engine/utils/aacstream/improvements_decision_test.go:30 | ── #1 Stream segment 0 immediately (already wired via DownloadMVSegmentsStreaming) ── | open |  |  |
| engine/utils/aacstream | TestImprovement05_ArbitraryChunkBoundariesReassemble | Test | engine/utils/aacstream/improvements_decision_test.go:85 | ── #5 Arbitrary HTTP/pipe chunk boundaries are safe for a length-prefixed fMP4 ── | open |  |  |
| engine/utils/aacstream | TestImprovement06_MoofByteOffsetIndexBuildable | Test | engine/utils/aacstream/improvements_decision_test.go:116 | ── #6 A time→byte-offset seek index is buildable from the remuxed stream ── | open |  |  |
| engine/utils/aacstream | TestInvalidateKey_Idempotent | Test | engine/utils/aacstream/key_cache_test.go:56 |  | open |  |  |
| engine/utils/aacstream | TestInvalidateKey_NoOpWhenAbsent | Test | engine/utils/aacstream/key_cache_test.go:51 |  | open |  |  |
| engine/utils/aacstream | TestInvalidateKey_RemovesFromCache | Test | engine/utils/aacstream/key_cache_test.go:37 |  | open |  |  |
| engine/utils/aacstream | TestKeyCache_ConcurrentSafe | Test | engine/utils/aacstream/key_cache_test.go:109 |  | open |  |  |
| engine/utils/aacstream | TestKeyCache_StoreAndLoad | Test | engine/utils/aacstream/key_cache_test.go:67 |  | open |  |  |
| engine/utils/aacstream | TestMVDecIndex_CorrectAndChunkInvariant | Test | engine/utils/aacstream/mvindex_test.go:61 |  | open |  |  |
| engine/utils/aacstream | TestMVLiveIndexEmptyBoxTerminates | Test | engine/utils/aacstream/mvindex_fuzz_test.go:49 | An empty (header-only) box must be consumed, not re-read forever. | open |  |  |
| engine/utils/aacstream | TestMVLiveIndex_FinalFragment | Test | engine/utils/aacstream/mvindex_test.go:271 | TestMVLiveIndex_FinalFragment verifies Finalize sets the last fragment's End. | open |  |  |
| engine/utils/aacstream | TestMVLiveIndex_FragByIndex | Test | engine/utils/aacstream/mvindex_test.go:206 | TestMVLiveIndex_FragByIndex verifies FragByIndex readiness logic: | open |  |  |
| engine/utils/aacstream | TestMVLiveIndex_FragByIndex_OutOfRange | Test | engine/utils/aacstream/mvindex_test.go:303 | TestMVLiveIndex_FragByIndex_OutOfRange verifies all out-of-range indices | open |  |  |
| engine/utils/aacstream | TestMVLiveIndex_FragIndexForTime_BackwardSeek | Test | engine/utils/aacstream/mvindex_test.go:358 | TestMVLiveIndex_FragIndexForTime_BackwardSeek validates instant-serve from base. | open |  |  |
| engine/utils/aacstream | TestMVLiveIndex_FragIndexForTime_DoneState | Test | engine/utils/aacstream/mvindex_test.go:393 | TestMVLiveIndex_FragIndexForTime_DoneState validates instant-serve when base is done | open |  |  |
| engine/utils/aacstream | TestMVLiveIndex_FragIndexForTime_ForwardSeek | Test | engine/utils/aacstream/mvindex_test.go:325 | TestMVLiveIndex_FragIndexForTime_ForwardSeek validates the "basePast" guard used | open |  |  |
| engine/utils/aacstream | TestMVLiveIndex_FragLimitFromMdatBeforeNextMoof | Test | engine/utils/aacstream/mvindex_test.go:428 | A live reader must be able to bound an open fragment without waiting for the | open |  |  |
| engine/utils/aacstream | TestMVLiveIndex_InitSize | Test | engine/utils/aacstream/mvindex_test.go:251 | TestMVLiveIndex_InitSize verifies InitSize is 0 before any bytes and | open |  |  |
| engine/utils/aacstream | TestMVLiveIndex_LookupAndEnd | Test | engine/utils/aacstream/mvindex_test.go:98 | TestMVLiveIndex_LookupAndEnd covers the growing-file seek index: Lookup returns | open |  |  |
| engine/utils/aacstream | TestMVLiveIndex_LookupComplete | Test | engine/utils/aacstream/mvindex_test.go:164 | TestMVLiveIndex_LookupComplete verifies that LookupComplete returns the latest | open |  |  |
| engine/utils/aacstream | TestNormalizeAudioFragKeepsDecodeTime | Test | engine/utils/aacstream/segment_fetch_test.go:42 |  | open |  |  |
| engine/utils/aacstream | TestPlanDirectSeekFallbackSignals | Test | engine/utils/aacstream/direct_test.go:194 |  | open |  |  |
| engine/utils/aacstream | TestPlanDirectSeekOnlyFetchesHeaders | Test | engine/utils/aacstream/direct_test.go:162 |  | open |  |  |
| engine/utils/aacstream | TestPlanDirectSeekPicksTargetFragment | Test | engine/utils/aacstream/direct_test.go:87 |  | open |  |  |
| engine/utils/aacstream | TestSetMaxBytesClampsNegative | Test | engine/utils/aacstream/cache_setmax_test.go:5 |  | open |  |  |
| engine/utils/aacstream | TestStableCacheKey | Test | engine/utils/aacstream/stablekey_test.go:8 | TestStableCacheKey verifies the download cache key is stable across Apple's | open |  |  |
| engine/utils/aacstream | TestStableCacheKeyKeepsByteRange | Test | engine/utils/aacstream/segment_fetch_test.go:13 |  | open |  |  |
| engine/utils/aacstream | TestWaitBackgroundHonoursCancellation | Test | engine/utils/aacstream/priority_test.go:76 |  | open |  |  |
| engine/utils/aacstream/cdm | TestCorruptIdentityFallsThroughToTheNextSource | Test | engine/utils/aacstream/cdm/identity_test.go:263 |  | open |  |  |
| engine/utils/aacstream/cdm | TestGenerateIdentityProducesValidStructures | Test | engine/utils/aacstream/cdm/identity_test.go:33 | TestGenerateIdentityProducesValidStructures verifies that generateIdentity returns | open |  |  |
| engine/utils/aacstream/cdm | TestGenerateIdentityTwoCallsProduceDifferentKeys | Test | engine/utils/aacstream/cdm/identity_test.go:100 | TestGenerateIdentityTwoCallsProduceDifferentKeys verifies that each call generates | open |  |  |
| engine/utils/aacstream/cdm | TestInitConstantsConcurrentCallersAgree | Test | engine/utils/aacstream/cdm/identity_test.go:232 |  | open |  |  |
| engine/utils/aacstream/cdm | TestInitConstantsGeneratesAndPersistsOnFirstRun | Test | engine/utils/aacstream/cdm/identity_test.go:116 | TestInitConstantsGeneratesAndPersistsOnFirstRun verifies that when no identity | open |  |  |
| engine/utils/aacstream/cdm | TestInitConstantsLoadsPersistedIdentityOnSecondRun | Test | engine/utils/aacstream/cdm/identity_test.go:153 | TestInitConstantsLoadsPersistedIdentityOnSecondRun verifies that a second | open |  |  |
| engine/utils/aacstream/cdm | TestInitConstantsMigratesLegacyIdentityAndDoesNotGenerate | Test | engine/utils/aacstream/cdm/identity_test.go:199 |  | open |  |  |
| engine/utils/aacstream/cdm | TestInitConstantsPrefersConfiguredIdentity | Test | engine/utils/aacstream/cdm/identity_test.go:16 |  | open |  |  |
| engine/utils/aacstream/cdm | TestValidKey | Test | engine/utils/aacstream/cdm/identity_test.go:291 |  | open |  |  |
| engine/utils/aacstream/cdm | TestWriteFileAtomic | Test | engine/utils/aacstream/cdm/identity_test.go:175 |  | open |  |  |
| engine/utils/alacstream | TestCbcsDecryptSampleFullSampleALAC | Test | engine/utils/alacstream/decrypt_sample_test.go:69 | ALAC: whole-sample encryption (pattern 0:0), no subsamples; the tail that is | open |  |  |
| engine/utils/alacstream | TestCbcsDecryptSampleRejectsOversizedSubsample | Test | engine/utils/alacstream/decrypt_bounds_test.go:13 | A senc subsample that claims more protected bytes than the sample holds | open |  |  |
| engine/utils/alacstream | TestCbcsDecryptSampleStripePatternWithSubsamples | Test | engine/utils/alacstream/decrypt_sample_test.go:88 | Video: 1:9 stripe pattern inside protected subsamples, clear headers between. | open |  |  |
| engine/utils/alacstream | TestCbcsDecryptSamplesDecryptsEverySample | Test | engine/utils/alacstream/decrypt_sample_test.go:109 |  | open |  |  |
| engine/utils/alacstream | TestCbcsDecryptSamplesRejectsShortSenc | Test | engine/utils/alacstream/decrypt_bounds_test.go:22 |  | open |  |  |
| engine/utils/alacstream | TestClose_WritesFiveZeroBytes | Test | engine/utils/alacstream/alacstream_test.go:234 | TestClose_WritesFiveZeroBytes verifies the wire format of CLOSE. | open |  |  |
| engine/utils/alacstream | TestFilterSbgpSgpd_Empty | Test | engine/utils/alacstream/alacstream_test.go:361 | TestFilterSbgpSgpd_Empty verifies empty slice input returns empty output and | open |  |  |
| engine/utils/alacstream | TestReadInitSegment_MoovOnly | Test | engine/utils/alacstream/alacstream_test.go:130 | TestReadInitSegment_MoovOnly verifies that a stream with moov but no ftyp | open |  |  |
| engine/utils/alacstream | TestReadInitSegment_MultipleUnknownBoxes | Test | engine/utils/alacstream/alacstream_test.go:114 | TestReadInitSegment_MultipleUnknownBoxes verifies that many leading unknown | open |  |  |
| engine/utils/alacstream | TestReadInitSegment_NoMoov | Test | engine/utils/alacstream/alacstream_test.go:152 | TestReadInitSegment_NoMoov verifies that a stream with no moov box returns | open |  |  |
| engine/utils/alacstream | TestReadInitSegment_OffsetAdvances | Test | engine/utils/alacstream/alacstream_test.go:170 | TestReadInitSegment_OffsetAdvances verifies that the returned offset reflects | open |  |  |
| engine/utils/alacstream | TestReadInitSegment_OffsetAdvancesWithSkippedBoxes | Test | engine/utils/alacstream/alacstream_test.go:190 | TestReadInitSegment_OffsetAdvancesWithSkippedBoxes verifies that skipped | open |  |  |
| engine/utils/alacstream | TestReadInitSegment_StandardOrder | Test | engine/utils/alacstream/alacstream_test.go:56 | TestReadInitSegment_StandardOrder verifies the common ftyp+moov sequence. | open |  |  |
| engine/utils/alacstream | TestReadInitSegment_UnknownBoxBeforeSequence | Test | engine/utils/alacstream/alacstream_test.go:78 | TestReadInitSegment_UnknownBoxBeforeSequence verifies that boxes with types | open |  |  |
| engine/utils/alacstream | TestReadNextFragment_EmptyStream | Test | engine/utils/alacstream/alacstream_test.go:315 | TestReadNextFragment_EmptyStream verifies that EOF on an empty stream returns | open |  |  |
| engine/utils/alacstream | TestReadNextFragment_MoofMdat | Test | engine/utils/alacstream/alacstream_test.go:329 | TestReadNextFragment_MoofMdat verifies basic moof+mdat fragment detection. | open |  |  |
| engine/utils/alacstream | TestSendString_LengthPrefixEncoding | Test | engine/utils/alacstream/alacstream_test.go:255 | TestSendString_LengthPrefixEncoding verifies the 1-byte-length + string format. | open |  |  |
| engine/utils/alacstream | TestSwitchKeysAndSendStringWireFormat | Test | engine/utils/alacstream/decrypt_sample_test.go:129 |  | open |  |  |
| engine/utils/alacstream | TestSwitchKeysThenSendString | Test | engine/utils/alacstream/alacstream_test.go:281 | TestSwitchKeysThenSendString verifies that the composite key-setup sequence | open |  |  |
| engine/utils/alacstream | TestSwitchKeys_WritesFourZeroBytes | Test | engine/utils/alacstream/alacstream_test.go:214 | TestSwitchKeys_WritesFourZeroBytes verifies the wire format of SWITCH_KEYS. | open |  |  |
| engine/utils/ampapi | TestFetchTrackPagesCapsRunawayPagination | Test | engine/utils/ampapi/pages_test.go:35 |  | open |  |  |
| engine/utils/ampapi | TestFetchTrackPagesFollowsNextAndSendsMUT | Test | engine/utils/ampapi/pages_test.go:12 |  | open |  |  |
| engine/utils/lyrics | TestConvertersRejectMalformedTTML | Test | engine/utils/lyrics/lyrics_root_test.go:5 |  | open |  |  |
| engine/utils/lyrics | TestParseLRCBeginTimeFractions | Test | engine/utils/lyrics/lyrics_root_test.go:16 |  | open |  |  |
| engine/utils/lyrics | TestParseTtmlMs | Test | engine/utils/lyrics/lyrics_root_test.go:46 |  | open |  |  |
| engine/utils/lyrics | TestSyllableConverterSkipsComments | Test | engine/utils/lyrics/lyrics_root_test.go:35 |  | open |  |  |
| engine/utils/mvlabel | TestSetGetConcurrent | Test | engine/utils/mvlabel/mvlabel_test.go:8 |  | open |  |  |
