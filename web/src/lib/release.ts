import { changelogSummary } from "@hmziqrs/brand-core/changelog";
import source from "../../../CHANGELOG.md?raw";

// why: the kit takes the first intro line as a plain-text release title, but CHANGELOG.md writes it as a Markdown blockquote.
export const changelog = source.replace(/^> (.+)$/gm, (_line, summary: string) => summary.replaceAll("`", ""));
export const changelogBody = source.slice(source.indexOf("\n## ")).trim();
export const { latest } = changelogSummary(changelog);
