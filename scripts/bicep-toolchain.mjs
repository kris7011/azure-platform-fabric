import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { chmodSync, existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
export const bicepVersion = '0.47.16';
const releases = {
  'win32-x64': ['bicep-win-x64.exe', '3f343ab1ce41feac156464adee3dc499cb6c197366fc731aed276192011d867c'],
  'linux-x64': ['bicep-linux-x64', '64c345a58e0c3e48b1bc98a4e62d6b3adb1d238281297de3400aeafb2697aa5a'],
  'linux-arm64': ['bicep-linux-arm64', '4406214cc274cfac7c821552aec2178b80aec637d91ed8b244282964c1cf24e3'],
  'darwin-arm64': ['bicep-osx-arm64', '68046a084c88503cf6bd11dacf2a1c4ffcb7e3ac9c6b310d295e024af21bbea4'],
  'darwin-x64': ['bicep-osx-x64', '8ba5771b5261413d88583829f2ea24509eb65b06d899620c17283ecb60d5ca73'],
};
export const sha256 = (bytes) => createHash('sha256').update(bytes).digest('hex');

export async function bicep() {
  const platform = releases[`${process.platform}-${process.arch}`];
  if (!platform) throw new Error('No pinned Bicep build for this OS and CPU');
  const [asset, digest] = platform;
  const cache = join(root, '.local-tools', `bicep-${bicepVersion}`);
  const binary = join(cache, asset);
  if (!existsSync(binary)) {
    const url = `https://github.com/Azure/bicep/releases/download/v${bicepVersion}/${asset}`;
    const response = await fetch(url, {signal: AbortSignal.timeout(120_000)});
    if (!response.ok) throw new Error(`Bicep download returned HTTP ${response.status}`);
    const bytes = Buffer.from(await response.arrayBuffer());
    if (sha256(bytes) !== digest) throw new Error('Bicep release checksum mismatch');
    mkdirSync(cache, {recursive: true});
    const temporary = `${binary}.${process.pid}.tmp`;
    writeFileSync(temporary, bytes, {mode: 0o755});
    renameSync(temporary, binary);
  }
  if (sha256(readFileSync(binary)) !== digest) throw new Error('Cached Bicep checksum mismatch');
  if (process.platform !== 'win32') chmodSync(binary, 0o755);
  return (...args) => {
    const result = spawnSync(binary, args, {cwd: root, encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'], env: {...process.env, BICEP_CLI_TELEMETRY_OPTOUT: 'true'}});
    if (result.error) throw result.error;
    if (result.status !== 0 || result.stderr.trim()) {
      throw new Error(`Bicep ${args[0]} failed validation\n${result.stderr}`);
    }
    return result.stdout;
  };
}

export function compile(run, command, source, destination) {
  mkdirSync(dirname(destination), {recursive: true});
  run(command, source, '--no-restore', '--outfile', destination);
}
