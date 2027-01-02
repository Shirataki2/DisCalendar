import { describe, expect, it } from "vitest";
import type { PollOption } from "@/lib/api/types";
import { translate } from "@/lib/i18n";
import { pollInviteeStates, remindMessages } from "./poll-invitees";

describe("pollInviteeStates", () => {
  it("答えていない候補が残る人を未回答として先に並べる", () => {
    const options = [{ id: 1 }, { id: 2 }] as PollOption[];
    const invitees = [
      { user_id: "1", answered: 2 },
      { user_id: "2", answered: 1 },
      { user_id: "3", answered: 0 },
    ];
    expect(
      pollInviteeStates({ invitees, options }).map((i) => [i.user_id, i.done]),
    ).toEqual([
      ["2", false],
      ["3", false],
      ["1", true],
    ]);
  });
});

it("呼びかけの結果はすべて英語でも表示できる", () => {
  for (const message of Object.values(remindMessages))
    expect(translate("en", message, { count: 1 })).not.toMatch(
      /[ぁ-んァ-ヶ一-龠]/,
    );
});
