import { describePermissionCodes } from "@/lib/channel-permissions";
import { type Language, type MessageValues, translate } from "@/lib/i18n";
import type { ApiErrorBody, ApiErrorKind } from "./types";

/** ブラウザから見た API のプレフィックス。next.config.ts の rewrites で Rust API へプロキシされる */
export const API_PREFIX = "/local/api";

export class ApiError extends Error {
  constructor(
    readonly status: number,
    readonly kind: ApiErrorKind | "unknown",
    message: string,
  ) {
    super(message);
    this.name = "ApiError";
  }
}

export interface RequestOptions {
  method?: "GET" | "POST" | "PUT" | "DELETE";
  /** JSON として送る */
  body?: unknown;
  signal?: AbortSignal;
}

/** API を 1 回呼び出す関数。ブラウザ (apiFetch) と RSC (serverApiFetch) で実装が違う */
export type ApiFetcher = <T>(
  path: string,
  options?: RequestOptions,
) => Promise<T>;

/**
 * ブラウザから API を呼び出してレスポンス JSON を返す (204 は undefined)。
 * 2xx 以外は ApiError を投げる。同一オリジンなのでセッション cookie は自動で付く
 * (Activity ではトークンを Authorization ヘッダーで付ける。withAuthToken)
 */
export const apiFetch: ApiFetcher = async <T>(
  path: string,
  options: RequestOptions = {},
): Promise<T> => {
  const res = await fetch(
    `${API_PREFIX}${path}`,
    withAuthToken(buildInit(options), apiAuthToken),
  );
  return handleResponse<T>(res);
};

/**
 * cookie の代わりに送る署名付きセッショントークン。Discord の Activity (#350) は第三者の iframe で
 * cookie が届かないので、ログイン後にここへ入れて `Authorization: Bearer` で送る。
 * 通常の Web では null のままで、従来どおり cookie で認証する
 */
let apiAuthToken: string | null = null;

export function setApiAuthToken(token: string | null) {
  apiAuthToken = token;
}

export function withAuthToken(
  init: RequestInit,
  token: string | null,
): RequestInit {
  if (!token) {
    return init;
  }
  return {
    ...init,
    headers: {
      ...(init.headers as Record<string, string> | undefined),
      authorization: `Bearer ${token}`,
    },
  };
}

export function buildInit(options: RequestOptions): RequestInit {
  const hasBody = options.body !== undefined;
  return {
    method: options.method ?? "GET",
    headers: hasBody ? { "content-type": "application/json" } : undefined,
    body: hasBody ? JSON.stringify(options.body) : undefined,
    signal: options.signal,
  };
}

export async function handleResponse<T>(res: Response): Promise<T> {
  if (res.status === 204) {
    return undefined as T;
  }
  if (!res.ok) {
    throw await toApiError(res);
  }
  return (await res.json()) as T;
}

async function toApiError(res: Response): Promise<ApiError> {
  let body: Partial<ApiErrorBody> | null = null;
  try {
    body = (await res.json()) as Partial<ApiErrorBody>;
  } catch {
    // JSON でないレスポンス (プロキシ先に届かなかった場合など)
  }
  return new ApiError(
    res.status,
    body?.error ?? "unknown",
    body?.message ?? `API request failed with status ${res.status}`,
  );
}

/** ユーザーに見せるエラーメッセージ。既定は日本語 */
export function describeApiError(
  error: unknown,
  language: Language = "ja",
): string {
  const t = (message: string, values?: MessageValues) =>
    translate(language, message, values);
  if (!(error instanceof ApiError)) {
    return error instanceof Error && error.name === "AbortError"
      ? t("通信が中断されました")
      : t("通信に失敗しました。ネットワークを確認してください");
  }
  const detail = () => {
    // ICS/JSON パーサーの診断部分は保持し、利用者向けの接頭辞だけを翻訳する。
    for (const prefix of [
      "ICS ファイルを解析できません: ",
      "JSON を読み取れません: ",
    ]) {
      if (error.message.startsWith(prefix))
        return t(`${prefix}{detail}`, {
          detail: error.message.slice(prefix.length),
        });
    }
    return t(error.message);
  };
  switch (error.kind) {
    case "unauthorized":
      return t("ログインの有効期限が切れました。再度ログインしてください");
    case "forbidden": {
      if (
        error.message ===
        "missing Discord channel permissions to modify this linked Discord event"
      ) {
        return t(
          "連携先の Discord チャンネルでイベントを変更・削除する権限がないため保存できませんでした",
        );
      }
      const channelPermPrefix = "missing Discord channel permissions: ";
      if (error.message.startsWith(channelPermPrefix)) {
        const permissions = describePermissionCodes(
          error.message.slice(channelPermPrefix.length),
          language,
        );
        return t(
          "選択したチャンネルであなたに{permissions}の権限がないため保存できませんでした。チャンネルの権限設定を確認するか、別のチャンネル・場所を選んでください",
          { permissions },
        );
      }
      return t("この操作を行う権限がありません");
    }
    case "bot_permission": {
      const channelPermPrefix =
        "the bot lacks required permissions in the selected channel: ";
      if (error.message.startsWith(channelPermPrefix)) {
        const permissions = describePermissionCodes(
          error.message.slice(channelPermPrefix.length),
          language,
        );
        return t(
          "選択したチャンネルで Bot に{permissions}の権限がないため Discord に反映できませんでした。チャンネルの権限設定で Bot に権限を与えるか、別のチャンネル・場所を選んでください",
          { permissions },
        );
      }
      return t(
        "Bot に「イベントの作成」権限がないため Discord に反映できませんでした。Bot を招待し直すと利用できます (使い方の「サーバーに導入する」)",
      );
    }
    case "not_found":
      return t("対象が見つかりません (他のユーザーが削除した可能性があります)");
    case "bad_request":
      if (
        error.message.startsWith("the selected Discord channel was not found")
      ) {
        return t(
          "選択した Discord チャンネルが見つかりません (削除されたか、権限が変わった可能性があります)。別のチャンネルを選ぶか「場所を入力」に切り替えてください",
        );
      }
      if (
        error.message ===
        "Discord does not allow editing an active or finished scheduled event"
      ) {
        return t(
          "開始済みまたは終了済みの Discord イベントは変更できません。日時や場所を変える場合は連携を解除してください",
        );
      }
      return t("入力内容が正しくありません ({detail})", {
        detail: detail(),
      });
    case "conflict":
      return t(
        "他の更新と同時に行われたため保存できませんでした。もう一度お試しください",
      );
    case "discord_unresolved":
      return t(
        "Discord への反映結果を確認できていない予定があるため、変更・削除できません。やり直しても解消しないので、サポートサーバーで知らせてください",
      );
    case "rate_limited":
      return t(
        "Discord API の制限中です。しばらく待ってから再度お試しください",
      );
    case "too_many_requests":
      return t(
        "メンバーの確認が多すぎます。1分ほど待ってから再試行してください",
      );
    case "unavailable":
      return t("この機能は現在使えません ({detail})", {
        detail: detail(),
      });
    case "discord_error":
      return t(
        "Discord との通信に失敗しました。時間をおいて再度お試しください",
      );
    default:
      return t("サーバーでエラーが発生しました ({status})", {
        status: error.status,
      });
  }
}
