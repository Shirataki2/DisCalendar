/** api のエラー応答 (`{error, message}`)。本文が無い・JSON でないときは空にする */
export async function readApiError(
  response: Response,
): Promise<{ error?: string; message?: string }> {
  const body: unknown = await response.json().catch(() => null);
  if (typeof body !== "object" || body === null) return {};
  const { error, message } = body as Record<string, unknown>;
  return {
    ...(typeof error === "string" && { error }),
    ...(typeof message === "string" && { message }),
  };
}

/** api の理由と、次に何をすべきかの案内を分けて AI に返す */
export function toolError(
  status: number,
  error: { error?: string; message?: string },
  guidance: string,
) {
  return {
    isError: true,
    structuredContent: { http_status: status, ...error },
    content: [
      {
        type: "text" as const,
        text: `HTTP ${status}${error.message ? `: ${error.message}` : ""}`,
      },
      { type: "text" as const, text: guidance },
    ],
  };
}
