import { changelogSummary } from "@hmziqrs/brand-core/changelog";
import { brandkit_kit_changelog_latest_release } from "$paraglide/messages/brandkit_kit_changelog_latest_release.js";
import source from "../../../CHANGELOG.md?raw";

// why: the kit takes the first intro line as a plain-text release title, but CHANGELOG.md writes it as a Markdown blockquote.
export const changelog = source.replace(/^> (.+)$/gm, (_line, summary: string) => summary.replaceAll("`", ""));
export const changelogBody = source.slice(source.indexOf("\n## ")).trim();

const { latest } = changelogSummary(changelog);
if (!latest) throw new Error("CHANGELOG.md has no released version.");

export const latestVersion = latest.v;
export const footer = {
  status: { label: `${brandkit_kit_changelog_latest_release()} v${latestVersion}`, href: "/changelog/" },
};
