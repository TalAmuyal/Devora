import fs from 'node:fs';
import path from 'node:path';

/** Makes `name`, a template of one section with `text`, the profile's default (ADR-012). */
export function setDefaultTemplate(profilePath: string, name: string, text: string): void {
  for (const [folder, file, content] of [['sections', `${name}.md`, text], ['templates', `${name}.template`, `${name}\n`]]) {
    fs.mkdirSync(path.join(profilePath, folder), { recursive: true });
    fs.writeFileSync(path.join(profilePath, folder, file), content);
  }
  const configPath = path.join(profilePath, 'config.json');
  const config = JSON.parse(fs.readFileSync(configPath, 'utf8'));
  config.agent = { ...config.agent, template: name };
  fs.writeFileSync(configPath, JSON.stringify(config));
}
