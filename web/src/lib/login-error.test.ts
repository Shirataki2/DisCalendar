import { describe, expect, it } from "vitest";
import { translate } from "./i18n";
import { loginErrorCode, loginErrorMessage } from "./login-error";

describe("ログイン失敗の案内", () => {
  it("error が無ければ何も出さない", () => {
    expect(loginErrorCode(undefined)).toBeUndefined();
  });

  it("コードの形をした値だけをそのまま表示する", () => {
    expect(loginErrorCode("state_mismatch")).toBe("state_mismatch");
    for (const value of ["", "<b>x</b>", "電話してください", ["a", "b"]])
      expect(loginErrorCode(value)).toBe("unknown");
  });

  it.each([
    "access_denied",
    "state_mismatch",
    "state_not_found",
    "account_not_linked",
    "unable_to_create_user",
  ])("%s の案内に英訳がある", (code) => {
    const message = loginErrorMessage(code);
    expect(translate("en", message)).not.toBe(message);
  });
});
