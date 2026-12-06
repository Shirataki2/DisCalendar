use anyhow::Context as _;
use discalendar_bot::config::Config;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer as _;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt as _;

fn main() -> anyhow::Result<()> {
    // .env は開発用。本番は環境変数を直接渡す想定なのでファイルがなくてもエラーにしない
    dotenvy::dotenv().ok();

    // エラー監視 (#17)。DSN と environment は sentry が環境変数 (SENTRY_DSN / SENTRY_ENVIRONMENT) から
    // 読み、SENTRY_DSN が未設定なら何も送らない。送信は専用スレッドで行われるため async ランタイムの
    // 開始前に初期化する必要があり、#[tokio::main] をやめてランタイムを手で作っている。
    // ガードは main を抜けるときに drop され、送信待ちのイベントを flush する
    let _sentry = sentry::init(
        sentry::ClientOptions::new()
            .maybe_release(sentry::release_name!())
            .sample_rate(sentry_sample_rate()),
    );

    tracing_subscriber::registry()
        .with(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,discalendar_bot=debug,sqlx=warn")),
        )
        .with(fmt_layer())
        // ERROR をイベントとして Sentry へ送り、WARN 以下はパンくずとして直近のイベントに添える。
        // ただしコマンドの panic だけは panic integration が (スタックトレース付きで) 送るので、
        // poise が拾ったあとのログはパンくずに落として二重送信を防ぐ (error.rs のコメント参照)
        .with(sentry_layer())
        .init();

    // 起動に失敗してプロセスが終わるときも Sentry に残す。設定の読み込み・DB 接続・Gateway 接続の失敗は
    // Err を返すだけで tracing にも panic にも乗らず、そのままでは監視から漏れる (Bot が立ち上がらない
    // 障害ほど気づきたい)。ここで拾った ERROR は _sentry の drop 時に flush される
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
        .block_on(discalendar_bot::run(config))
}

/// ログの出力形式 (#104)。`LOG_FORMAT=json` のときだけ 1 行 1 JSON にする
/// (コンテナログを Grafana Alloy が Loki へ送るときに、レベルなどを取り出せるようにするため)。
/// 未設定なら人が読む形式のまま (cargo run やローカルの `docker compose logs`)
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
/// の既定 (INFO 以上の span を送る・ERROR をイベント・WARN / INFO をパンくず) を個別の layer で組み直したもの。
/// コマンドの panic を poise が拾ったあとのログは、ERROR でもイベントにせずパンくずに落とす
fn sentry_layer<S>() -> impl tracing_subscriber::Layer<S>
where
    S: tracing::Subscriber + for<'a> LookupSpan<'a>,
{
    use sentry::integrations::tracing::{BreadcrumbLayer, ErrorLayer, SpanLayer};
    use tracing::Level;
    use tracing_subscriber::filter::{LevelFilter, filter_fn};

    let is_command_panic = |metadata: &tracing::Metadata<'_>| {
        metadata.target() == discalendar_bot::error::COMMAND_PANIC_LOG_TARGET
    };
    SpanLayer::new()
        .with_filter(LevelFilter::INFO)
        .and_then(
            BreadcrumbLayer::new().with_filter(filter_fn(move |metadata| {
                matches!(*metadata.level(), Level::WARN | Level::INFO) || is_command_panic(metadata)
            })),
        )
        .and_then(ErrorLayer::new().with_filter(filter_fn(move |metadata| {
            *metadata.level() == Level::ERROR && !is_command_panic(metadata)
        })))
}

/// SENTRY_SAMPLE_RATE (0.0〜1.0、既定 1.0)。同種エラーの嵐が無料枠 (5,000 件/月) を
/// 使い切りそうなときに、再デプロイなしで送信率を絞るための逃し弁
fn sentry_sample_rate() -> f32 {
    std::env::var("SENTRY_SAMPLE_RATE")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        // ClientOptions::sample_rate は範囲外だと panic するので丸める
        .map(|v| v.clamp(0.0, 1.0))
        .unwrap_or(1.0)
}
