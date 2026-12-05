// E2E をローカルで分割して同時に流す (pnpm e2e:parallel)。
//
// テストは DB と admin ギルドを共有するので 1 つの環境の中では直列にしか動かせない (playwright.config.ts の workers: 1)。
// CI と同じく --shard でファイル単位に分け、分割ごとに別の DB・ポート・next dev の出力先を持つ環境を
// 1 台の上に並べて立てる。テスト側の書き換えは要らない。
//
//   pnpm e2e:parallel                      # 4 分割
//   pnpm e2e:parallel --shards=6           # 分割数を変える (E2E_SHARDS でも可)
//   pnpm e2e:parallel e2e/events.spec.ts   # それ以外の引数は各 playwright test にそのまま渡す
//
// 分割 i (1 始まり) が使うもの:
// - ポート: web 3110+i / api 8280+i / Discord モック 8300+i / 添付ストレージのモック 8320+i
// - DB: 通常の E2E 用 DB 名に _i を付けたもの (無ければ作られる。開始時に中身を消す)
// - next dev の出力先 .next-e2e/i/dist/ (git 管理外。2 回目以降は Turbopack のキャッシュが効く)
// - storageState e2e/.auth/user-i.json、成果物 test-results/shard-i/
import { spawn, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { parseEnv } from "node:util";

const WEB_DIR = path.resolve(import.meta.dirname, "..");
const REPO_ROOT = path.resolve(WEB_DIR, "..");

const { shards, passthrough } = parseArgs(process.argv.slice(2));
const baseDatabaseUrl = resolveBaseDatabaseUrl();

// api は分割ごとに cargo run すると target/ のロックを取り合うので、先に 1 回だけビルドしてバイナリを共有する
let apiCommand = process.env.E2E_API_COMMAND;
if (!apiCommand) {
  console.log("[e2e:parallel] api をビルドしています (cargo build)");
  const build = spawnSync(
    "cargo",
    ["build", "-p", "discalendar-api", "--features", "webhook-e2e"],
    {
      cwd: REPO_ROOT,
      stdio: "inherit",
      env: { ...process.env, SQLX_OFFLINE: "true" },
    },
  );
  if (build.status !== 0) process.exit(build.status ?? 1);
  const targetDir = path.resolve(
    REPO_ROOT,
    process.env.CARGO_TARGET_DIR ?? "target",
  );
  apiCommand = path.join(targetDir, "debug/discalendar-api");
}

console.log(`[e2e:parallel] ${shards} 分割で実行します`);
const startedAt = Date.now();
const children = [];
// Ctrl+C で全分割を止める。detached なのでプロセスグループごとに送る。
// Playwright は SIGINT のときに自分が立てた api / next dev を片付けるので、SIGTERM でも SIGINT を送り、
// 全分割が終わるのを待ってから (下の Promise.all の後で) 終了する。2 回目は待たずに強制終了する
let interrupted = false;
for (const signal of ["SIGINT", "SIGTERM"]) {
  process.on(signal, () => {
    for (const child of children) {
      try {
        process.kill(-child.pid, interrupted ? "SIGKILL" : "SIGINT");
      } catch {
        // 既に終わっている
      }
    }
    if (interrupted) process.exit(130);
    interrupted = true;
    console.error("[e2e:parallel] 止めています (もう一度で強制終了)");
  });
}

const results = await Promise.all(
  Array.from({ length: shards }, (_, index) => runShard(index + 1)),
);

const elapsed = ((Date.now() - startedAt) / 1000).toFixed(0);
const failed = results.filter((r) => r.code !== 0);
console.log("");
for (const r of results) {
  console.log(
    `[${r.shard}/${shards}] ${r.code === 0 ? "成功" : `失敗 (終了コード ${r.code})`} ${r.summary ?? ""}`,
  );
}
console.log(
  failed.length === 0
    ? `[e2e:parallel] すべて成功 (${elapsed} 秒)`
    : `[e2e:parallel] ${failed.length} 分割が失敗 (${elapsed} 秒)。失敗時の成果物は test-results/shard-<番号>/`,
);
process.exit(failed.length === 0 ? 0 : 1);

function runShard(shard) {
  const shardDir = `.next-e2e/${shard}`;
  const distDir = `${shardDir}/dist`;
  // next.config.ts は E2E_NEXT_DIST_DIR のとき tsconfig も <distDir>/../tsconfig.json を使う。
  // Next はここに include などを書き足すので、本物の tsconfig.json を汚さないように使い捨てのものを置く
  // (Turbopack は出力先の中のファイルを読まないので、出力先の外 (1 つ上) に置く)
  mkdirSync(path.join(WEB_DIR, shardDir), { recursive: true });
  const tsconfig = path.join(WEB_DIR, shardDir, "tsconfig.json");
  if (!existsSync(tsconfig)) {
    writeFileSync(
      tsconfig,
      `${JSON.stringify({ extends: "../../tsconfig.json" }, null, 2)}\n`,
    );
  }

  const env = {
    ...process.env,
    E2E_WEB_PORT: String(3110 + shard),
    E2E_API_PORT: String(8280 + shard),
    E2E_DISCORD_MOCK_PORT: String(8300 + shard),
    E2E_ATTACHMENT_PORT: String(8320 + shard),
    E2E_DATABASE_URL: withDatabaseSuffix(baseDatabaseUrl, `_${shard}`),
    E2E_STORAGE_STATE: `e2e/.auth/user-${shard}.json`,
    E2E_OUTPUT_DIR: `test-results/shard-${shard}`,
    E2E_NEXT_DIST_DIR: distDir,
    E2E_API_COMMAND: apiCommand,
    // 各分割の出力が混ざるので色を付けない
    FORCE_COLOR: "0",
  };
  const prefix = `[${shard}/${shards}] `;
  const child = spawn(
    "pnpm",
    [
      "exec",
      "playwright",
      "test",
      `--shard=${shard}/${shards}`,
      ...passthrough,
    ],
    { cwd: WEB_DIR, env, stdio: ["ignore", "pipe", "pipe"], detached: true },
  );
  children.push(child);

  let summary;
  const pipe = (stream, out) => {
    let buffer = "";
    stream.on("data", (chunk) => {
      buffer += chunk;
      const lines = buffer.split("\n");
      buffer = lines.pop() ?? "";
      for (const line of lines) {
        // list reporter の最後の集計 ("  12 passed (1.2m)" など) を拾っておく
        const m = line.match(/^\s+(\d+ (passed|failed|flaky|skipped).*)$/);
        if (m) summary = summary ? `${summary}, ${m[1]}` : m[1];
        out.write(`${prefix}${line}\n`);
      }
    });
    stream.on("end", () => {
      if (buffer) out.write(`${prefix}${buffer}\n`);
    });
  };
  pipe(child.stdout, process.stdout);
  pipe(child.stderr, process.stderr);

  return new Promise((resolve) => {
    child.on("close", (code, signal) =>
      resolve({ shard, code: code ?? (signal ? 1 : 0), summary }),
    );
  });
}

function parseArgs(args) {
  let shards = Number(process.env.E2E_SHARDS ?? 4);
  const passthrough = [];
  for (const arg of args) {
    const m = arg.match(/^--shards=(\d+)$/);
    if (m) shards = Number(m[1]);
    else if (arg !== "--") passthrough.push(arg);
  }
  if (!Number.isInteger(shards) || shards < 1 || shards > 9) {
    console.error("[e2e:parallel] 分割数は 1〜9 にしてください");
    process.exit(1);
  }
  if (passthrough.some((a) => a.startsWith("--shard"))) {
    console.error(
      "[e2e:parallel] --shard は指定できません (分割はこのスクリプトが決めます)",
    );
    process.exit(1);
  }
  return { shards, passthrough };
}

/** e2e/env.ts の resolveDatabaseUrl と同じ優先順 (E2E_DATABASE_URL → web/.env.local の DATABASE_URL の DB 名差し替え → 既定) */
function resolveBaseDatabaseUrl() {
  if (process.env.E2E_DATABASE_URL) return process.env.E2E_DATABASE_URL;
  const file = path.join(WEB_DIR, ".env.local");
  const local = existsSync(file)
    ? parseEnv(readFileSync(file, "utf8")).DATABASE_URL
    : undefined;
  if (local) {
    const parsed = new URL(local);
    parsed.pathname = "/discalendar_e2e";
    return parsed.toString();
  }
  return "postgres://postgres:postgres@localhost:5432/discalendar_e2e";
}

function withDatabaseSuffix(url, suffix) {
  const parsed = new URL(url);
  const name = decodeURIComponent(parsed.pathname.replace(/^\//, ""));
  parsed.pathname = `/${encodeURIComponent(`${name}${suffix}`)}`;
  return parsed.toString();
}
