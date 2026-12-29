// Better Auth の user.email は必須で一意。Discord にメールアドレスを登録していない人 (電話番号だけで登録した人など) は
// 取得できないので、Discord のユーザー ID から作った値で埋める (#515)。
// `.invalid` は実在しないことが保証された TLD (RFC 2606) なので、他人のメールアドレスと一致することも届くこともない
const PLACEHOLDER_DOMAIN = "discord.invalid";

export function placeholderEmail(discordUserId: string): string {
  return `${discordUserId}@${PLACEHOLDER_DOMAIN}`;
}

export function isPlaceholderEmail(email: string): boolean {
  return email.endsWith(`@${PLACEHOLDER_DOMAIN}`);
}

/** 管理コンソールでの表示。仮の値を実在のメールアドレスと見間違えないようにする */
export function displayEmail(email: string): string {
  return isPlaceholderEmail(email) ? "メールアドレスなし" : email;
}
