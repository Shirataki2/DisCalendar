use anyhow::Context as _;
use discalendar_support_bot::config::Config;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer as _;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt as _;

// 起動の形は bot/src/main.rs と同じ (Sentry の送信スレッドを先に立てるため、ランタイムは手で作る)
fn main() -> anyhow::Result<()> {
    // .env は開発用。本番は環境変数を直接渡す想定なのでファイルがなくてもエラーにしない
    dotenvy::dotenv().ok();

    // DSN と environment は sentry が環境変数 (SENTRY_DSN / SENTRY_ENVIRONMENT) から読む。
    // compose / .env.example と同じ SUPPORT_BOT_SENTRY_DSN でも渡せる (SENTRY_DSN があればそちらを優先)。
    // どちらも未設定なら何も送らない
    let mut options = sentry::ClientOptions::new()
        .maybe_release(sentry::release_name!())
        .sample_rate(sentry_sample_rate());
    if std::env::var_os("SENTRY_DSN").is_none() {
        options.dsn = std::env::var("SUPPORT_BOT_SENTRY_DSN")
            .ok()
            .and_then(|dsn| dsn.parse().ok());
    }
    let _sentry = sentry::init(options);

    tracing_subscriber::registry()
        .with(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,discalendar_support_bot=debug,sqlx=warn")),
        )
        .with(fmt_layer())
        // ERROR をイベントとして Sentry へ送り、WARN 以下はパンくずとして直近のイベントに添える
        .with(sentry_layer())
        .init();

    // 設定の読み込み・DB 接続・Gateway 接続の失敗も Sentry に残す
    let result = start();
    if let Err(error) = &result {
        tracing::error!(error = ?error, "fatal error; shutting down");
    }
    result
}

fn start() -> anyhow::Result<()> {
    let config = Config::from_env()?;
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to build tokio runtime")?
        .block_on(discalendar_support_bot::run(config))
}

/// `LOG_FORMAT=json` のときだけ 1 行 1 JSON にする (Grafana Alloy が Loki へ送るときにレベルを取り出すため)
fn fmt_layer<S>() -> Box<dyn tracing_subscriber::Layer<S> + Send + Sync>
where
    S: tracing::Subscriber + for<'a> LookupSpan<'a>,
{
    if std::env::var("LOG_FORMAT").is_ok_and(|format| format.eq_ignore_ascii_case("json")) {
        tracing_subscriber::fmt::layer().json().boxed()
    } else {
        tracing_subscriber::fmt::layer().boxed()
    }
}

/// Sentry へ送る tracing の layer。sentry 0.49.6 で非推奨になった `sentry::integrations::tracing::layer()`
/// の既定 (INFO 以上の span を送る・ERROR をイベント・WARN / INFO をパンくず) を個別の layer で組み直したもの
fn sentry_layer<S>() -> impl tracing_subscriber::Layer<S>
where
    S: tracing::Subscriber + for<'a> LookupSpan<'a>,
{
    use sentry::integrations::tracing::{BreadcrumbLayer, ErrorLayer, SpanLayer};
    use tracing::Level;
    use tracing_subscriber::filter::{LevelFilter, filter_fn};

    SpanLayer::new()
        .with_filter(LevelFilter::INFO)
        .and_then(BreadcrumbLayer::new().with_filter(filter_fn(|metadata| {
            matches!(*metadata.level(), Level::WARN | Level::INFO)
        })))
        .and_then(ErrorLayer::new().with_filter(LevelFilter::ERROR))
}

/// SENTRY_SAMPLE_RATE (0.0〜1.0、既定 1.0)
fn sentry_sample_rate() -> f32 {
    std::env::var("SENTRY_SAMPLE_RATE")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        // ClientOptions::sample_rate は範囲外だと panic するので丸める
        .map(|v| v.clamp(0.0, 1.0))
        .unwrap_or(1.0)
}
