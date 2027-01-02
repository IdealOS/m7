//! Prints the protocol crate's wire types as one JSON Schema document (draft
//! 2020-12). `make protocol` writes it to `crates/protocol/schema.json` and
//! generates `sdk/src/protocol.ts` from it with `tools/gen-protocol.ts`.
//!
//! Besides the types under `$defs`, the document carries the protocol's constants
//! under `x-constants`, which JSON Schema has no keyword for.

// The constants are one `json!` object, which expands a level per entry.
#![recursion_limit = "512"]

use protocol::bus::{self, code};
use protocol::{backup, broker, db, net, passwords, perm, pty, secrets};
use serde_json::{Value, json};

fn document() -> Value {
    let mut g = schemars::generate::SchemaSettings::draft2020_12().into_generator();
    g.subschema_for::<protocol::Message>();
    g.subschema_for::<protocol::Commit>();
    g.subschema_for::<protocol::OpenWindowParams>();
    g.subschema_for::<protocol::WindowEvent>();
    g.subschema_for::<protocol::Clipboard>();
    g.subschema_for::<protocol::scene::CheckStyleParams>();
    g.subschema_for::<protocol::scene::SetStyleParams>();
    g.subschema_for::<protocol::scene::AnswerCloseParams>();
    g.subschema_for::<protocol::scene::RaiseWindowParams>();
    g.subschema_for::<protocol::scene::RaiseAppParams>();
    g.subschema_for::<protocol::scene::KeepWindowParams>();
    g.subschema_for::<protocol::scene::FullScreenParams>();
    g.subschema_for::<protocol::scene::FullScreenResult>();
    g.subschema_for::<protocol::scene::RaiseWindowResult>();
    g.subschema_for::<protocol::scene::ExportCanvasParams>();
    g.subschema_for::<protocol::scene::ExportCanvasResult>();
    g.subschema_for::<protocol::scene::CheckStyleResult>();
    g.subschema_for::<protocol::scene::CommitResult>();
    g.subschema_for::<protocol::scene::SystemStyleResult>();
    g.subschema_for::<db::SpliceParams>();
    g.subschema_for::<protocol::session::AppParams>();
    g.subschema_for::<protocol::session::AppsResult>();
    g.subschema_for::<protocol::session::WindowLayout>();
    g.subschema_for::<protocol::session::KeptResult>();
    g.subschema_for::<protocol::session::OpenInAppParams>();
    g.subschema_for::<protocol::session::TimeZoneParams>();
    g.subschema_for::<protocol::session::LanguageParams>();
    g.subschema_for::<protocol::session::SuspendParams>();
    g.subschema_for::<protocol::session::Suspended>();
    g.subschema_for::<protocol::session::OpenedIn>();
    g.subschema_for::<protocol::session::OpenedDoc>();
    g.subschema_for::<protocol::session::LogsParams>();
    g.subschema_for::<protocol::session::LogsResult>();
    g.subschema_for::<broker::HelloResult>();
    g.subschema_for::<broker::NameParams>();
    g.subschema_for::<broker::ListResult>();
    g.subschema_for::<broker::AdoptParams>();
    g.subschema_for::<broker::AdoptResult>();
    g.subschema_for::<broker::TapEvent>();
    g.subschema_for::<broker::TapAppParams>();
    g.subschema_for::<broker::TapAppEvent>();
    g.subschema_for::<db::Doc>();
    g.subschema_for::<db::Query>();
    g.subschema_for::<db::CreateParams>();
    g.subschema_for::<db::CreateAllParams>();
    g.subschema_for::<db::IdParams>();
    g.subschema_for::<db::UpdateParams>();
    g.subschema_for::<db::SearchParams>();
    g.subschema_for::<db::FindParams>();
    g.subschema_for::<db::FindResult>();
    g.subschema_for::<db::DocsResult>();
    g.subschema_for::<db::SearchResult>();
    g.subschema_for::<db::EraseParams>();
    g.subschema_for::<db::EraseResult>();
    g.subschema_for::<db::HistoryResult>();
    g.subschema_for::<db::AtParams>();
    g.subschema_for::<db::AtResult>();
    g.subschema_for::<db::ChangesParams>();
    g.subschema_for::<db::ChangesResult>();
    g.subschema_for::<db::UndoParams>();
    g.subschema_for::<db::UndoResult>();
    g.subschema_for::<db::TimelineParams>();
    g.subschema_for::<db::TimelineResult>();
    g.subschema_for::<db::DeletedParams>();
    g.subschema_for::<db::DeletedResult>();
    g.subschema_for::<db::PutBackParams>();
    g.subschema_for::<db::UndoEditsParams>();
    g.subschema_for::<db::WatchEvent>();
    g.subschema_for::<db::LinksResult>();
    g.subschema_for::<db::DiffParams>();
    g.subschema_for::<db::DiffResult>();
    g.subschema_for::<db::SchemasResult>();
    g.subschema_for::<db::RestorePointsResult>();
    g.subschema_for::<db::TakeRestorePointResult>();
    g.subschema_for::<db::GoBackParams>();
    g.subschema_for::<db::GoBackResult>();
    g.subschema_for::<db::PinParams>();
    g.subschema_for::<db::CompactResult>();
    g.subschema_for::<db::CacheBlobParams>();
    g.subschema_for::<db::CacheUsageResult>();
    g.subschema_for::<db::MissingBlobsParams>();
    g.subschema_for::<db::MissingBlobsResult>();
    g.subschema_for::<db::SyncTypes>();
    g.subschema_for::<db::SyncRecord>();
    g.subschema_for::<db::SyncOutgoingParams>();
    g.subschema_for::<db::SyncOutgoing>();
    g.subschema_for::<db::SyncSentParams>();
    g.subschema_for::<db::SyncImportParams>();
    g.subschema_for::<db::SyncImported>();
    g.subschema_for::<db::SyncSkipped>();
    g.subschema_for::<db::TrimParams>();
    g.subschema_for::<db::TrimResult>();
    g.subschema_for::<db::VacuumResult>();
    g.subschema_for::<db::BodiesParams>();
    g.subschema_for::<db::BodiesResult>();
    g.subschema_for::<db::HashParams>();
    g.subschema_for::<db::BlobInfo>();
    g.subschema_for::<protocol::scene::ControlInputParams>();
    g.subschema_for::<protocol::computers::SetParams>();
    g.subschema_for::<protocol::computers::ComputerParams>();
    g.subschema_for::<protocol::computers::ComputersStatus>();
    g.subschema_for::<protocol::scene::ControlState>();
    g.subschema_for::<protocol::scene::PromptParams>();
    g.subschema_for::<protocol::scene::PromptResult>();
    g.subschema_for::<protocol::scene::AskComputerParams>();
    g.subschema_for::<perm::Grant>();
    g.subschema_for::<perm::GrantsParams>();
    g.subschema_for::<perm::GrantsResult>();
    g.subschema_for::<perm::RequestParams>();
    g.subschema_for::<perm::RequestResult>();
    g.subschema_for::<perm::GrantParams>();
    g.subschema_for::<perm::RevokeParams>();
    g.subschema_for::<perm::RevokeResult>();
    g.subschema_for::<perm::AuditParams>();
    g.subschema_for::<perm::AuditResult>();
    g.subschema_for::<secrets::PutParams>();
    g.subschema_for::<secrets::NameParams>();
    g.subschema_for::<secrets::GetResult>();
    g.subschema_for::<secrets::ListResult>();
    g.subschema_for::<passwords::VaultStatus>();
    g.subschema_for::<protocol::scene::AskPassphraseParams>();
    g.subschema_for::<protocol::scene::ActivateParams>();
    g.subschema_for::<protocol::scene::WindowActionsResult>();
    g.subschema_for::<protocol::scene::RunActionParams>();
    g.subschema_for::<protocol::scene::DescribeKeymapParams>();
    g.subschema_for::<protocol::scene::KeymapDescription>();
    g.subschema_for::<protocol::scene::CaptureChordParams>();
    g.subschema_for::<protocol::scene::CapturedChord>();
    g.subschema_for::<protocol::scene::WatchDevicesParams>();
    g.subschema_for::<protocol::scene::DeviceEvent>();
    g.subschema_for::<protocol::scene::ActionDone>();
    g.subschema_for::<protocol::scene::AskPassphraseResult>();
    g.subschema_for::<passwords::SetupParams>();
    g.subschema_for::<passwords::UnlockParams>();
    g.subschema_for::<passwords::ChangePassphraseParams>();
    g.subschema_for::<passwords::OriginParams>();
    g.subschema_for::<passwords::GetLoginParams>();
    g.subschema_for::<passwords::LoginIdParams>();
    g.subschema_for::<passwords::RestoreVaultParams>();
    g.subschema_for::<passwords::ResetPassphraseParams>();
    g.subschema_for::<passwords::SetResetKeyParams>();
    g.subschema_for::<passwords::RestoredVault>();
    g.subschema_for::<passwords::SavedLoginsResult>();
    g.subschema_for::<passwords::SavedLogin>();
    g.subschema_for::<passwords::PutLoginParams>();
    g.subschema_for::<passwords::PutLoginResult>();
    g.subschema_for::<passwords::ImportLoginsParams>();
    g.subschema_for::<passwords::ImportedLogins>();
    g.subschema_for::<pty::OpenParams>();
    g.subschema_for::<pty::SessionEvent>();
    g.subschema_for::<pty::IdParams>();
    g.subschema_for::<pty::WriteParams>();
    g.subschema_for::<pty::ResizeParams>();
    g.subschema_for::<pty::ScreenFrame>();
    g.subschema_for::<net::NetStatus>();
    g.subschema_for::<net::NetworksParams>();
    g.subschema_for::<net::NetworksResult>();
    g.subschema_for::<net::ConnectParams>();
    g.subschema_for::<net::SsidParams>();
    g.subschema_for::<net::WifiParams>();
    g.subschema_for::<net::BandParams>();
    g.subschema_for::<net::SshStatus>();
    g.subschema_for::<net::SshOnResult>();
    g.subschema_for::<protocol::bluetooth::BtStatus>();
    g.subschema_for::<protocol::bluetooth::PowerParams>();
    g.subschema_for::<protocol::bluetooth::ScanParams>();
    g.subschema_for::<protocol::bluetooth::AddressParams>();
    g.subschema_for::<protocol::print::PrintersResult>();
    g.subschema_for::<protocol::print::PrinterParams>();
    g.subschema_for::<protocol::print::PrinterDetails>();
    g.subschema_for::<protocol::print::AskToPrintParams>();
    g.subschema_for::<protocol::print::AskToPrintResult>();
    g.subschema_for::<protocol::print::PrintParams>();
    g.subschema_for::<protocol::print::PrintResult>();
    g.subschema_for::<protocol::print::CancelPrintParams>();
    g.subschema_for::<protocol::print::PrintJobs>();
    g.subschema_for::<protocol::print::DefaultPrinter>();
    g.subschema_for::<protocol::remote::RemoteKeyResult>();
    g.subschema_for::<protocol::remote::RemoteServer>();
    g.subschema_for::<protocol::remote::RemoteServersResult>();
    g.subschema_for::<protocol::remote::RemoteProbeParams>();
    g.subschema_for::<protocol::remote::RemoteProbeResult>();
    g.subschema_for::<protocol::remote::AddRemoteServerParams>();
    g.subschema_for::<protocol::remote::RemoteServerParams>();
    g.subschema_for::<protocol::remote::RemoteSignInParams>();
    g.subschema_for::<protocol::remote::RemoteSignInResult>();
    g.subschema_for::<protocol::remote::RemoteListParams>();
    g.subschema_for::<protocol::remote::RemoteEntry>();
    g.subschema_for::<protocol::remote::RemoteListResult>();
    g.subschema_for::<protocol::remote::RemoteOpenParams>();
    g.subschema_for::<protocol::remote::RemoteOpenResult>();
    g.subschema_for::<protocol::remote::RemoteDocParams>();
    g.subschema_for::<protocol::remote::RemoteTheirsResult>();
    g.subschema_for::<protocol::remote::RemoteKeep>();
    g.subschema_for::<protocol::remote::RemoteResolveParams>();
    g.subschema_for::<protocol::remote::RemoteState>();
    g.subschema_for::<protocol::remote::RemoteStatus>();
    g.subschema_for::<protocol::remote::RemoteSource>();
    g.subschema_for::<protocol::sched::Wakeup>();
    g.subschema_for::<protocol::sched::SetWakeupParams>();
    g.subschema_for::<protocol::sched::WakeupKeyParams>();
    g.subschema_for::<protocol::sched::ListWakeupsParams>();
    g.subschema_for::<protocol::sched::WakeupsResult>();
    g.subschema_for::<protocol::spell::LanguagesResult>();
    g.subschema_for::<protocol::spell::CheckParams>();
    g.subschema_for::<protocol::spell::CheckResult>();
    g.subschema_for::<protocol::spell::SuggestParams>();
    g.subschema_for::<protocol::spell::SuggestResult>();
    g.subschema_for::<protocol::spell::WordParams>();
    g.subschema_for::<protocol::spell::WordsResult>();
    g.subschema_for::<protocol::spell::LicenceParams>();
    g.subschema_for::<protocol::spell::LicenceResult>();
    g.subschema_for::<protocol::weather::PlaceSearchParams>();
    g.subschema_for::<protocol::weather::PlaceSearchResult>();
    g.subschema_for::<protocol::weather::WeatherParams>();
    g.subschema_for::<protocol::weather::Weather>();
    g.subschema_for::<protocol::weblite::WebLiteParams>();
    g.subschema_for::<protocol::weblite::WebLitePage>();
    g.subschema_for::<protocol::weblite::WebLitePicture>();
    g.subschema_for::<protocol::zim::ArchivesResult>();
    g.subschema_for::<protocol::zim::ArchiveParams>();
    g.subschema_for::<protocol::zim::ZimSearchParams>();
    g.subschema_for::<protocol::zim::ZimSearchResult>();
    g.subschema_for::<protocol::zim::ArticleParams>();
    g.subschema_for::<protocol::zim::Article>();
    g.subschema_for::<protocol::zim::ZimHit>();
    g.subschema_for::<protocol::social::AccountsResult>();
    g.subschema_for::<protocol::social::ConnectBlueskyParams>();
    g.subschema_for::<protocol::social::AccountParams>();
    g.subschema_for::<protocol::social::PostParams>();
    g.subschema_for::<protocol::social::Posted>();
    g.subschema_for::<protocol::social::ScheduleParams>();
    g.subschema_for::<protocol::social::UnscheduleParams>();
    g.subschema_for::<protocol::social::TimelineParams>();
    g.subschema_for::<protocol::social::TimelinePage>();
    g.subschema_for::<protocol::social::PictureParams>();
    g.subschema_for::<protocol::social::FeedPicture>();
    g.subschema_for::<protocol::chat::ChatStatus>();
    g.subschema_for::<protocol::chat::SignInParams>();
    g.subschema_for::<protocol::chat::SignInEvent>();
    g.subschema_for::<protocol::chat::AccountParams>();
    g.subschema_for::<protocol::chat::VerifyEvent>();
    g.subschema_for::<protocol::chat::VerifyAnswerParams>();
    g.subschema_for::<protocol::chat::RecoverParams>();
    g.subschema_for::<protocol::chat::TypingParams>();
    g.subschema_for::<protocol::chat::PresenceEvent>();
    g.subschema_for::<protocol::speech::VoicesResult>();
    g.subschema_for::<protocol::speech::SpeakParams>();
    g.subschema_for::<protocol::speech::SpeakPart>();
    g.subschema_for::<protocol::speech::SpeakResult>();
    g.subschema_for::<protocol::speech::RecognizersResult>();
    g.subschema_for::<protocol::speech::ListenParams>();
    g.subschema_for::<protocol::speech::ListenPart>();
    g.subschema_for::<protocol::speech::ListenResult>();
    g.subschema_for::<protocol::synth::PlayParams>();
    g.subschema_for::<protocol::synth::PlayResult>();
    g.subschema_for::<protocol::synth::StopParams>();
    g.subschema_for::<protocol::synth::SavedSound>();
    g.subschema_for::<protocol::audio::AudioStatus>();
    g.subschema_for::<protocol::audio::PlayParams>();
    g.subschema_for::<protocol::audio::EnqueueParams>();
    g.subschema_for::<protocol::audio::IndexParams>();
    g.subschema_for::<protocol::audio::SeekParams>();
    g.subschema_for::<protocol::audio::VolumeParams>();
    g.subschema_for::<protocol::audio::ShuffleParams>();
    g.subschema_for::<protocol::audio::RepeatParams>();
    g.subschema_for::<protocol::audio::Leveling>();
    g.subschema_for::<protocol::audio::OutputsResult>();
    g.subschema_for::<protocol::audio::InputsResult>();
    g.subschema_for::<protocol::audio::RecordParams>();
    g.subschema_for::<protocol::audio::RecordOpened>();
    g.subschema_for::<protocol::surface::AttachParams>();
    g.subschema_for::<protocol::surface::ReleaseParams>();
    g.subschema_for::<protocol::surface::VisibleParams>();
    g.subschema_for::<protocol::surface::SurfacePart>();
    g.subschema_for::<protocol::surface::InputParams>();
    g.subschema_for::<protocol::surface::SurfaceInput>();
    g.subschema_for::<protocol::surface::OfferSurfaceParams>();
    g.subschema_for::<protocol::surface::SurfaceEvent>();
    g.subschema_for::<protocol::surface::DrawSurfaceParams>();
    g.subschema_for::<protocol::web::OpenParams>();
    g.subschema_for::<protocol::web::NavigateParams>();
    g.subschema_for::<protocol::web::PageParams>();
    g.subschema_for::<protocol::web::PageEvent>();
    g.subschema_for::<protocol::web::LoginsParams>();
    g.subschema_for::<protocol::web::PageLogins>();
    g.subschema_for::<protocol::web::LoginChoice>();
    g.subschema_for::<protocol::web::FillParams>();
    g.subschema_for::<protocol::web::Filled>();
    g.subschema_for::<protocol::pdf::OpenDocParams>();
    g.subschema_for::<protocol::pdf::PageSizes>();
    g.subschema_for::<protocol::pdf::DocEvent>();
    g.subschema_for::<protocol::pdf::TextParams>();
    g.subschema_for::<protocol::pdf::TextResult>();
    g.subschema_for::<protocol::video::OpenVideoParams>();
    g.subschema_for::<protocol::video::SessionParams>();
    g.subschema_for::<protocol::video::SeekParams>();
    g.subschema_for::<protocol::video::VideoEvent>();
    g.subschema_for::<protocol::video::Decodes>();
    g.subschema_for::<protocol::video::DescribeParams>();
    g.subschema_for::<protocol::video::VideoInfo>();
    g.subschema_for::<protocol::video::CutPoints>();
    g.subschema_for::<protocol::video::CutParams>();
    g.subschema_for::<protocol::video::CutResult>();
    g.subschema_for::<protocol::dev::UiSaveParams>();
    g.subschema_for::<protocol::dev::UiSaveResult>();
    g.subschema_for::<protocol::dev::SourceReadParams>();
    g.subschema_for::<protocol::dev::SourceReadResult>();
    g.subschema_for::<protocol::dev::SourceFilesParams>();
    g.subschema_for::<protocol::dev::SourceFilesResult>();
    g.subschema_for::<backup::BackupStatus>();
    g.subschema_for::<backup::DriveParams>();
    g.subschema_for::<backup::BackedUp>();
    g.subschema_for::<backup::BackupsResult>();
    g.subschema_for::<backup::RestoreBackupParams>();
    g.subschema_for::<backup::GoBackToParams>();
    g.subschema_for::<backup::WentBack>();
    g.subschema_for::<backup::OffsiteSetupParams>();
    g.subschema_for::<backup::OffsiteSetUp>();
    g.subschema_for::<backup::OffsiteSettingsParams>();
    g.subschema_for::<backup::OffsiteBackedUp>();
    g.subschema_for::<backup::OffsiteTestParams>();
    g.subschema_for::<backup::OffsiteTested>();
    g.subschema_for::<backup::SyncStatus>();
    g.subschema_for::<backup::SyncSettingsParams>();
    g.subschema_for::<backup::SyncRun>();
    g.subschema_for::<protocol::import::DrivesResult>();
    g.subschema_for::<protocol::import::ComputersResult>();
    g.subschema_for::<protocol::import::SharesParams>();
    g.subschema_for::<protocol::import::SharesResult>();
    g.subschema_for::<protocol::import::LoginParams>();
    g.subschema_for::<protocol::import::LoginsResult>();
    g.subschema_for::<protocol::import::LogoutParams>();
    g.subschema_for::<protocol::import::BrowseParams>();
    g.subschema_for::<protocol::import::BrowseResult>();
    g.subschema_for::<protocol::import::ImportParams>();
    g.subschema_for::<protocol::import::ImportStatus>();
    g.subschema_for::<protocol::import::Origin>();
    g.subschema_for::<protocol::import::FindCoversParams>();
    g.subschema_for::<protocol::import::FoundCover>();
    g.subschema_for::<protocol::import::FindCoversResult>();
    g.subschema_for::<protocol::import::OpenPathParams>();
    g.subschema_for::<protocol::import::OpenFileParams>();
    g.subschema_for::<protocol::import::OpenResult>();
    g.subschema_for::<protocol::import::SavePdfParams>();
    g.subschema_for::<protocol::import::SavedPdf>();
    g.subschema_for::<protocol::import::SavedCapture>();
    g.subschema_for::<protocol::import::SaveCsvParams>();
    g.subschema_for::<protocol::import::SavedCsv>();
    g.subschema_for::<protocol::import::SaveExcelParams>();
    g.subschema_for::<protocol::import::SavedExcel>();
    g.subschema_for::<protocol::import::SaveWordParams>();
    g.subschema_for::<protocol::import::SavedWord>();
    g.subschema_for::<protocol::import::CopiedFile>();
    g.subschema_for::<protocol::import::TextFile>();
    g.subschema_for::<protocol::import::SaveTextParams>();
    g.subschema_for::<protocol::import::DeleteTextParams>();
    g.subschema_for::<protocol::progress::Part>();
    g.subschema_for::<protocol::mail::MailStatus>();
    g.subschema_for::<protocol::mail::ConnectParams>();
    g.subschema_for::<protocol::mail::LoginParams>();
    g.subschema_for::<protocol::mail::BackfillParams>();
    g.subschema_for::<protocol::mail::OpenAttachmentParams>();
    g.subschema_for::<protocol::session::InfoResult>();
    g.subschema_for::<protocol::session::AboutResult>();
    g.subschema_for::<protocol::scene::ScreenInfo>();
    g.subschema_for::<protocol::scene::CompositorGpuMemory>();
    g.subschema_for::<protocol::scene::ShareStatus>();
    g.subschema_for::<protocol::scene::ScreenshotParams>();
    g.subschema_for::<protocol::scene::ScreenshotResult>();
    g.subschema_for::<protocol::scene::InspectWindowsResult>();
    g.subschema_for::<protocol::scene::InspectTreeParams>();
    g.subschema_for::<protocol::scene::InspectTreeResult>();
    g.subschema_for::<protocol::scene::InspectAtParams>();
    g.subschema_for::<protocol::scene::InspectAtResult>();
    g.subschema_for::<protocol::scene::InspectOverlayParams>();
    g.subschema_for::<protocol::scene::InspectOverlayState>();
    g.subschema_for::<protocol::scene::InspectSetParams>();
    g.subschema_for::<protocol::scene::InspectResetParams>();
    g.subschema_for::<protocol::scene::InspectResetResult>();
    g.subschema_for::<protocol::scene::InspectPicked>();
    g.subschema_for::<protocol::scene::InspectInputParams>();
    g.subschema_for::<protocol::scene::InspectInputResult>();
    g.subschema_for::<protocol::scene::InspectBackgroundResult>();
    g.subschema_for::<protocol::scene::InspectSourceParams>();
    g.subschema_for::<protocol::scene::InspectSourceResult>();
    g.subschema_for::<db::TypesResult>();
    g.subschema_for::<db::StatsResult>();
    g.subschema_for::<db::LoadResult>();
    g.subschema_for::<db::UsageParams>();
    g.subschema_for::<db::UsageResult>();
    g.subschema_for::<protocol::sysmon::SampleParams>();
    g.subschema_for::<protocol::sysmon::Sample>();
    g.subschema_for::<protocol::activity::Activity>();
    g.subschema_for::<protocol::sysmon::BatteryStatus>();
    g.subschema_for::<protocol::activity::ActivityList>();
    let mut defs = g.take_definitions(true);

    // Broker error codes are string constants (services may send their own), so
    // they are listed here rather than derived.
    let codes: Vec<Value> =
        code::ALL.iter().map(|(value, doc)| json!({"const": value, "description": doc_text(doc)})).collect();
    defs.insert(
        "BrokerErrorCode".into(),
        json!({"description": "Error codes the broker itself sends. Services may send their own.", "oneOf": codes}),
    );

    let constant = |value: Value, description: &str| json!({"value": value, "description": description});
    let constants = json!({
        "PROTOCOL_VERSION": constant(protocol::VERSION.into(), "The version of the bus protocols these types are: it goes up with any change an older client would trip on. An app's is packed with it, and the broker refuses the app's requests to a service that no longer serves that version (`too_old`)."),
        "BROKER": constant(bus::BROKER.into(), "The broker's own name: `hello`, `claim`, `release` and `list` go to it, and `adopt`, with which session hands it connections for services and apps."),
        "TAP_TOPIC": constant(bus::TAP_TOPIC.into(), "The broker's trace of every message; only trusted connections may subscribe."),
        "TAP_BODY_BYTES": constant(broker::TAP_BODY_BYTES.into(), "How much of each message's body (as JSON) a `tap_app` part carries."),
        "DEFAULT_TIMEOUT_MS": constant(bus::DEFAULT_TIMEOUT_MS.into(), "How long the broker waits for a response before answering `timeout` itself, unless the request sets `timeout_ms`."),
        "MAX_TIMEOUT_MS": constant(bus::MAX_TIMEOUT_MS.into(), "Longest `timeout_ms` the broker honors; longer ones are shortened to this."),
        "MAX_PENDING_REQUESTS": constant(bus::MAX_PENDING_REQUESTS.into(), "Most requests one connection may have waiting for an answer at once; past it the broker answers `limit_exceeded`."),
        "MAX_STREAMS": constant(bus::MAX_STREAMS.into(), "Most streamed requests one connection may have open at once; they don't count against `MAX_PENDING_REQUESTS`."),
        "MAX_SUBSCRIPTIONS": constant(bus::MAX_SUBSCRIPTIONS.into(), "Most subscription patterns one connection may hold."),
        "MAX_NAMES": constant(bus::MAX_NAMES.into(), "Most service names one connection may claim."),
        "DB_SERVICE": constant(db::SERVICE.into(), "The name the database service claims."),
        "MAX_QUERY_LIMIT": constant(db::MAX_QUERY_LIMIT.into(), "Most documents one query returns; a larger `limit` is an error."),
        "DEFAULT_QUERY_LIMIT": constant(db::DEFAULT_QUERY_LIMIT.into(), "The `limit` a query gets when it names none."),
        "MAX_WATCHES": constant(db::MAX_WATCHES.into(), "Most live queries (`watch`) the database service keeps open at once, across every caller."),
        "MAX_BLOB_BYTES": constant(db::MAX_BLOB_BYTES.into(), "Largest blob `put_blob` takes."),
        "COMPOSITOR_SERVICE": constant(protocol::scene::SERVICE.into(), "The name the compositor claims."),
        "WINDOW_CONTENT": constant(protocol::scene::CONTENT.into(), "The node id of a window's content area in that window's commits."),
        "MAX_WINDOW_NODES": constant(protocol::scene::MAX_WINDOW_NODES.into(), "Most nodes one window may hold."),
        "MAX_NODE_STYLES": constant(protocol::scene::MAX_NODE_STYLES.into(), "Most nodes of one window that may have a style sheet of their own."),
        "CLIP_TYPE": constant(protocol::scene::CLIP_TYPE.into(), "The type of clipboard history's documents, which the compositor makes as items are copied."),
        "CLIP_HISTORY": constant(protocol::scene::CLIP_HISTORY.into(), "How many items clipboard history keeps; the oldest go as new ones come."),
        "MAX_INSPECT_NODES": constant(protocol::scene::MAX_INSPECT_NODES.into(), "Most nodes inspect_tree describes; past it, it says how many it left out."),
        "INSPECT_EDITABLE": constant(json!(protocol::scene::INSPECT_EDITABLE), "Props inspect_set may change on an app's node."),
        "SESSION_SERVICE": constant(protocol::session::SERVICE.into(), "The name session claims."),
        "MAX_LOG_RECORDS": constant(protocol::session::MAX_LOG_RECORDS.into(), "Most log records session keeps for one app; the oldest go first."),
        "PERM_SERVICE": constant(perm::SERVICE.into(), "The name permd claims."),
        "GRANTS_TOPIC": constant(perm::GRANTS_TOPIC.into(), "Where permd publishes every grant whenever they change."),
        "SECRETS_SERVICE": constant(secrets::SERVICE.into(), "The name secretsd claims."),
        "PASSWORDS_SERVICE": constant(passwords::SERVICE.into(), "The name passwordsd claims."),
        "PASSWORDS_APP": constant(passwords::APP.into(), "The one app that may manage the password vault."),
        "PTY_SERVICE": constant(pty::SERVICE.into(), "The name ptyd claims."),
        "NET_SERVICE": constant(net::SERVICE.into(), "The name netd claims."),
        "BLUETOOTH_SERVICE": constant(protocol::bluetooth::SERVICE.into(), "The name btd claims."),
        "BLUETOOTH_SCAN_SECONDS": constant(protocol::bluetooth::SCAN_SECONDS.into(), "How long a Bluetooth scan runs, unless stopped sooner."),
        "BACKUP_SERVICE": constant(backup::SERVICE.into(), "The name backupd claims."),
        "IMPORT_SERVICE": constant(protocol::import::SERVICE.into(), "The name importd claims."),
        "MAIL_SERVICE": constant(protocol::mail::SERVICE.into(), "The name maild claims."),
        "MAIL_LOGIN_TIMEOUT_SECS": constant(protocol::mail::LOGIN_TIMEOUT_SECS.into(), "How long maild's `login` waits for the user to sign in, in seconds."),
        "MAIL_POLL_SECS": constant(protocol::mail::POLL_SECS.into(), "How often maild asks Gmail what changed, in seconds."),
        "AUDIO_SERVICE": constant(protocol::audio::SERVICE.into(), "The name audiod claims."),
        "MAX_QUEUE": constant(protocol::audio::MAX_QUEUE.into(), "Most tracks audiod's queue holds."),
        "AUDIO_OUTPUT_KEY": constant(protocol::audio::OUTPUT_KEY.into(), "The Setting that picks audiod's sound output: an id from `outputs`, or null for the default."),
        "AUDIO_INPUT_KEY": constant(protocol::audio::INPUT_KEY.into(), "The Setting that picks the microphone audiod records from: an id from `inputs`, or null for the first there is."),
        "AUDIO_LEVELING_KEY": constant(protocol::audio::LEVELING_KEY.into(), "The Setting that picks how audiod levels loudness: off, track or album."),
        "AUDIO_AUTO_SWITCH_KEY": constant(protocol::audio::AUTO_SWITCH_KEY.into(), "The Setting that says whether audiod plays to a Bluetooth headset as it connects: true (the default) or false."),
        "AUDIO_ALARMS_AT_ZERO_KEY": constant(protocol::audio::ALARMS_AT_ZERO_KEY.into(), "The Setting that says whether alarms are heard at volume 0: true, or false (the default)."),
        "AUDIO_ALARM_FLOOR": constant(protocol::audio::ALARM_FLOOR.into(), "The volume (0 to 1) alarms play at at least with audio.alarms_at_zero on."),
        "WEATHER_SERVICE": constant(protocol::weather::SERVICE.into(), "The name weatherd claims."),
        "WEBLITE_SERVICE": constant(protocol::weblite::SERVICE.into(), "The name weblited claims."),
        "ZIM_SERVICE": constant(protocol::zim::SERVICE.into(), "The name zimd claims."),
        "MAX_ZIM_HITS": constant(protocol::zim::MAX_HITS.into(), "The most hits zimd's search answers with."),
        "SOCIAL_SERVICE": constant(protocol::social::SERVICE.into(), "The name sociald claims."),
        "MAX_TIMELINE_LIMIT": constant(protocol::social::MAX_TIMELINE_LIMIT.into(), "The most posts one social timeline page has."),
        "SCHEDULED_LATE_MS": constant(protocol::social::SCHEDULED_LATE_MS.into(), "How late a scheduled social post may go out, in ms."),
        "BLUESKY_MAX_IMAGES": constant(protocol::social::BLUESKY_MAX_IMAGES.into(), "The most pictures a Bluesky post may have."),
        "BLUESKY_MAX_IMAGE_BYTES": constant(protocol::social::BLUESKY_MAX_IMAGE_BYTES.into(), "The largest picture Bluesky takes, in bytes."),
        "BLUESKY_MAX_ALT": constant(protocol::social::BLUESKY_MAX_ALT.into(), "The longest description of a Bluesky picture (graphemes)."),
        "BLUESKY_MAX_GRAPHEMES": constant(protocol::social::BLUESKY_MAX_GRAPHEMES.into(), "The most characters (graphemes) a Bluesky post may have."),
        "CHAT_SERVICE_PREFIX": constant(protocol::chat::SERVICE_PREFIX.into(), "What a chat service's name starts with; the rest is its kind (ChatAccount.service)."),
        "CHAT_MAX_TEXT_BYTES": constant(protocol::chat::MAX_TEXT_BYTES.into(), "Largest Message.text a chat service keeps, in bytes."),
        "CHAT_SNIPPET_CHARS": constant(protocol::chat::SNIPPET_CHARS.into(), "Longest Conversation.lastMessage.text, in characters."),
        "LOCATION_KEY": constant(protocol::weather::LOCATION_KEY.into(), "The Setting that says where the device is, for the weather: a Place."),
        "SPEECH_SERVICE": constant(protocol::speech::SERVICE.into(), "The name speechd claims."),
        "MAX_SPEECH_TEXT": constant(protocol::speech::MAX_TEXT.into(), "The longest text speechd's speak takes, in bytes."),
        "SYNTH_SERVICE": constant(protocol::synth::SERVICE.into(), "The name synthd claims."),
        "MAX_SYNTH_PLAYING": constant(protocol::synth::MAX_PLAYING.into(), "Most synth sounds playing at once."),
        "MAX_SYNTH_NODES": constant(protocol::synth::MAX_NODES.into(), "Most nodes in one synth sound."),
        "MAX_SYNTH_NOTES": constant(protocol::synth::MAX_NOTES.into(), "Most notes in one synth melody."),
        "SYNTH_STARTER_SOUNDS": constant(protocol::synth::STARTERS.into(), "The names of synthd's starter sounds, which play finds when no Sound document has the name."),
        "MAX_SYNTH_LENGTH": constant(protocol::synth::MAX_LENGTH.into(), "The longest a synth sound is held, in seconds."),
        "SYSMON_SERVICE": constant(protocol::sysmon::SERVICE.into(), "The name sysmond claims."),
        "SYSMON_INTERVAL_MS": constant(protocol::sysmon::INTERVAL_MS.into(), "How often sysmond's watch sends a sample."),
        "MAX_PROCESSES": constant(protocol::sysmon::MAX_PROCESSES.into(), "Most processes one sysmon sample lists."),
        "MAX_GRAPH_VALUES": constant(protocol::scene::MAX_GRAPH_VALUES.into(), "Most values a graph node draws; past it, the newest."),
        "WEB_SERVICE": constant(protocol::web::SERVICE.into(), "The name browser-host claims."),
        "MAX_PAGES": constant(protocol::web::MAX_PAGES.into(), "Most pages browser-host keeps open at once."),
        "REMOTE_SERVICE": constant(protocol::remote::SERVICE.into(), "The name remoted claims."),
        "MAX_REMOTE_FILE_BYTES": constant(protocol::remote::MAX_FILE_BYTES.into(), "The largest file remoted opens, in bytes."),
        "MAX_REMOTE_SERVERS": constant(protocol::remote::MAX_SERVERS.into(), "Most servers remoted keeps."),
        "REMOTE_WRITE_AFTER_MS": constant(protocol::remote::WRITE_AFTER_MS.into(), "How long after a remote document last changed remoted writes it back."),
        "DEFAULT_SSH_PORT": constant(protocol::remote::DEFAULT_PORT.into(), "The SSH port when a server names none."),
        "COMPUTERS_SERVICE": constant(protocol::computers::SERVICE.into(), "The name computersd claims."),
        "SCHED_SERVICE": constant(protocol::sched::SERVICE.into(), "The name schedd claims."),
        "MAX_WAKEUPS": constant(protocol::sched::MAX_WAKEUPS.into(), "Most wakeups one app may have set at once."),
        "MAX_WAKEUP_KEY": constant(protocol::sched::MAX_KEY.into(), "The longest wakeup key, in bytes."),
        "MAX_WAKEUP_NOTE": constant(protocol::sched::MAX_NOTE.into(), "The largest wakeup note, in bytes of JSON."),
        "SPELL_SERVICE": constant(protocol::spell::SERVICE.into(), "The name spelld claims."),
        "SPELLING_WORD_TYPE": constant(protocol::spell::WORD_TYPE.into(), "The type of the documents holding the person's own words."),
        "MAX_SPELL_TEXT": constant(protocol::spell::MAX_TEXT.into(), "The most text one spelling check takes, in bytes over all its texts."),
        "MAX_SPELL_WORD": constant(protocol::spell::MAX_WORD.into(), "The longest word that can be learned, in characters."),
        "KEEP_DUE_MS": constant(protocol::sched::KEEP_DUE_MS.into(), "How long a due wakeup waits for its app to listen before it's dropped."),
        "PRINT_SERVICE": constant(protocol::print::SERVICE.into(), "The name printd claims."),
        "PRINT_DEFAULT_KEY": constant(protocol::print::DEFAULT_KEY.into(), "The Setting that says which printer is the default: a DefaultPrinter."),
        "MAX_COPIES": constant(protocol::print::MAX_COPIES.into(), "Most copies of one print job."),
        "PDF_SERVICE": constant(protocol::pdf::SERVICE.into(), "The name pdfd claims."),
        "MAX_DOCUMENTS": constant(protocol::pdf::MAX_DOCUMENTS.into(), "Most documents pdfd keeps open at once."),
        "MAX_PDF_SURFACES": constant(protocol::pdf::MAX_SURFACES.into(), "Most pages of one document attached at once."),
        "MAX_SIZE_RUNS": constant(protocol::pdf::MAX_SIZE_RUNS.into(), "Most runs of page sizes an opened part lists."),
        "MAX_TEXT_CHARS": constant(protocol::pdf::MAX_TEXT_CHARS.into(), "Most characters of one page's text pdf's text gives."),
        "VIDEO_SERVICE": constant(protocol::video::SERVICE.into(), "The name videod claims."),
        "MAX_VIDEO_SESSIONS": constant(protocol::video::MAX_SESSIONS.into(), "Most videos videod plays at once."),
        "DEFAULT_FRAME_RATE": constant(protocol::video::DEFAULT_FRAME_RATE.into(), "The frame rate a Video that doesn't say is played at."),
        "DEV_SERVICE": constant(protocol::dev::SERVICE.into(), "The name devd claims (only in the desktop run-hosted starts on a Mac)."),
        "MAX_SURFACE_SIDE": constant(protocol::surface::MAX_SIDE.into(), "The largest surface, in pixels on a side."),
        "MAX_FRAME_BYTES": constant(bus::MAX_FRAME_BYTES.into(), "Largest frame the broker accepts, not counting the 4-byte length prefix."),
        "MAX_FDS_PER_MESSAGE": constant(protocol::unix::MAX_FDS_PER_MESSAGE.into(), "Most file descriptors one message may carry."),
    });

    let mut doc = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": "moxon:protocol",
        "title": "Moxon wire protocol",
        "description": "Bus frames are a 4-byte big-endian length followed by one UTF-8 JSON `Message`.",
        "$comment": "Generated from crates/protocol by crates/protocol-schema; do not edit. Run `make protocol`.",
        "x-constants": constants,
        "$defs": Value::Object(defs),
    });
    clean_descriptions(&mut doc);
    doc
}

/// A doc comment as `concat!` joined it: each line keeps rustdoc's leading space.
fn doc_text(doc: &str) -> String {
    doc.split('\n').map(str::trim).collect::<Vec<_>>().join("\n").trim().to_owned()
}

/// Rustdoc links (`` [`topic_matches`] ``) mean nothing outside Rust: keep just
/// the code span.
fn clean_descriptions(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, v) in map.iter_mut() {
                match v {
                    Value::String(text) if key == "description" => *text = strip_doc_links(text),
                    _ => clean_descriptions(v),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(clean_descriptions),
        _ => {}
    }
}

fn strip_doc_links(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("[`") {
        let Some(len) = rest[start..].find("`]") else { break };
        out.push_str(&rest[..start]);
        // Drop the crate path, keep the name: `crate::unix` -> `unix`.
        let name = &rest[start + 2..start + len];
        out.push('`');
        out.push_str(name.rsplit("::").next().unwrap_or(name));
        out.push('`');
        rest = &rest[start + len + 2..];
    }
    out.push_str(rest);
    out
}

fn render(doc: &Value) -> String {
    let mut text = serde_json::to_string_pretty(doc).expect("schema serializes");
    text.push('\n');
    text
}

fn main() {
    print!("{}", render(&document()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Map;

    /// Where the committed copy lives, relative to the workspace root.
    const SCHEMA_PATH: &str = "crates/protocol/schema.json";

    fn defs() -> Map<String, Value> {
        document()["$defs"].as_object().unwrap().clone()
    }

    /// The committed schema (and so the generated TypeScript) matches the Rust types.
    #[test]
    fn committed_schema_is_current() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let committed = std::fs::read_to_string(format!("{root}/{SCHEMA_PATH}")).unwrap_or_default();
        assert!(
            committed == render(&document()),
            "{SCHEMA_PATH} is out of date with crates/protocol; run `make protocol`"
        );
    }

    #[test]
    fn every_wire_type_is_exported() {
        let defs = defs();
        for name in [
            "Message",
            "Sender",
            "BusError",
            "BrokerErrorCode",
            "Commit",
            "SceneOp",
            "NodeKind",
            "HelloResult",
            "NameParams",
            "ListResult",
            "AdoptParams",
            "AdoptResult",
            "TapEvent",
            "TapAppParams",
            "TapAppEvent",
            "Doc",
            "Query",
            "OrderBy",
            "Direction",
            "CreateAllParams",
            "CreateParams",
            "IdParams",
            "UpdateParams",
            "SearchParams",
            "DocsResult",
            "InspectInputParams",
            "InputEvent",
        ] {
            assert!(defs.contains_key(name), "{name} missing");
        }
        let codes = defs["BrokerErrorCode"]["oneOf"].as_array().unwrap();
        assert_eq!(codes.len(), code::ALL.len());
        assert_eq!(codes[0]["const"], code::BAD_REQUEST);
        assert!(codes[0]["description"].as_str().unwrap().starts_with("The frame was valid JSON"));
    }

    #[test]
    fn rustdoc_links_become_code_spans() {
        assert_eq!(strip_doc_links("see [`crate::unix`] and [`x`]."), "see `unix` and `x`.");
        assert_eq!(strip_doc_links("a [`dangling"), "a [`dangling");
        assert!(!render(&document()).contains("[`"));
    }

    /// Optional fields are the ones serde may leave out; a client must send the rest.
    #[test]
    fn required_fields_follow_serde() {
        let defs = defs();
        let request = defs["Message"]["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["properties"]["kind"]["const"] == "request")
            .unwrap();
        assert_eq!(request["required"], json!(["kind", "id", "to", "method"]));
    }
}
