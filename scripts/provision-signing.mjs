#!/usr/bin/env node
// One-time setup of the certificate that signs this project's Mac app.
//
// macOS ties permissions such as microphone access to an app's signature. A self-signed certificate that
// never changes keeps that identity across updates. The public certificate is committed; the private key
// lives in GitHub Actions secrets and in this Mac's login Keychain, for releases built on this Mac.
import { spawnSync } from 'node:child_process';
import { X509Certificate, createPrivateKey, generateKeyPairSync } from 'node:crypto';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const secretName = 'MACOS_SIGNING_KEY_BASE64';

function execute(command, args, { input } = {}) {
  const result = spawnSync(command, args, { encoding: 'utf8', input, timeout: 60_000 });
  return { status: result.status ?? 1, stdout: result.stdout ?? '' };
}

function privateKey(encoded) {
  return createPrivateKey({ key: Buffer.from(encoded, 'base64'), format: 'der', type: 'pkcs8' });
}

export function fingerprint(pem) {
  return new X509Certificate(pem).fingerprint.replaceAll(':', '').toLowerCase();
}

function createCertificate(name, encoded, command) {
  const folder = mkdtempSync(path.join(os.tmpdir(), 'signing-'));
  try {
    const config = path.join(folder, 'openssl.cnf');
    writeFileSync(config, [
      '[req]', 'distinguished_name = subject', 'prompt = no', 'x509_extensions = codesign',
      '[subject]', 'CN = ' + name + ' release',
      '[codesign]', 'basicConstraints = critical,CA:false', 'keyUsage = critical,digitalSignature',
      'extendedKeyUsage = critical,codeSigning', 'subjectKeyIdentifier = hash', ''
    ].join('\n'));
    // The key is passed on stdin and never written to disk.
    const result = command('/usr/bin/openssl', ['req', '-new', '-x509', '-sha256', '-days', '10950',
      '-config', config, '-key', '/dev/stdin'], {
      input: privateKey(encoded).export({ format: 'pem', type: 'pkcs8' })
    });
    if (result.status !== 0) throw new Error('openssl could not create the certificate.');
    return new X509Certificate(result.stdout).toString();
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

export function provision({ args = process.argv.slice(2), command = execute, projectRoot = root,
  log = console.log } = {}) {
  if (args.some((arg) => arg !== '--check')) throw new Error('Usage: provision-signing.mjs [--check]');
  const check = args.includes('--check');
  const viewed = command('gh', ['repo', 'view', '--json', 'nameWithOwner', '-q', '.nameWithOwner']);
  const repo = viewed.stdout.trim();
  if (viewed.status !== 0 || !/^[\w.-]+\/[\w.-]+$/.test(repo)) {
    throw new Error('Cannot identify the GitHub repository. Check git origin and gh authentication.');
  }
  const installer = path.join(projectRoot, 'scripts', 'install.sh');
  const pin = /^certificate='[0-9a-f]*'$/m;
  if (!existsSync(installer) || !pin.test(readFileSync(installer, 'utf8'))) {
    throw new Error('scripts/install.sh has no certificate line to pin.');
  }

  const folder = path.join(projectRoot, 'apps', 'menubar', 'signing');
  const file = path.join(folder, 'release.pem');
  const service = repo + ' release signing key';
  const listed = command('gh', ['secret', 'list', '--repo', repo, '--json', 'name', '-q', '.[].name']);
  if (listed.status !== 0) throw new Error('Cannot list the GitHub Actions secrets of ' + repo + '.');
  const hasSecret = listed.stdout.split('\n').includes(secretName);
  const stored = command('security', ['find-generic-password', '-s', service, '-w']);
  // 44 is errSecItemNotFound. Anything else, such as a locked Keychain, must not look like "no key".
  if (stored.status !== 0 && stored.status !== 44) throw new Error('Cannot read the login Keychain.');
  let key = stored.status === 0 ? stored.stdout.trim() : '';
  let certificate = existsSync(file) ? readFileSync(file, 'utf8') : '';

  if (check) {
    log('Certificate in the repository: ' + (certificate ? fingerprint(certificate) : 'none'));
    log('Key in this Mac\'s Keychain: ' + (key ? 'present' : 'none'));
    log('Key in GitHub Actions: ' + (hasSecret ? 'present' : 'none'));
    return;
  }
  // A new certificate makes macOS ask every user for every permission again, so never replace one.
  if (!certificate && hasSecret) {
    throw new Error('GitHub has a signing key but apps/menubar/signing/release.pem is missing. ' +
      'Restore that file from Git history; do not create a new certificate.');
  }
  if (certificate && !key) {
    throw new Error('This Mac does not have the key for the committed certificate. Copy the Keychain item "' +
      service + '" from the Mac that has it; do not create a new certificate.');
  }

  if (!key) {
    key = generateKeyPairSync('rsa', { modulusLength: 3072 }).privateKey
      .export({ format: 'der', type: 'pkcs8' }).toString('base64');
    // security reads its command from stdin, which keeps the key out of the process list.
    command('security', ['-i'], {
      input: 'add-generic-password -a "' + repo + '" -s "' + service + '" -T /usr/bin/security -w "' + key + '"\n'
    });
    const saved = command('security', ['find-generic-password', '-s', service, '-w']);
    if (saved.status !== 0 || saved.stdout.trim() !== key) {
      throw new Error('Could not save the signing key in the login Keychain. Nothing else was changed.');
    }
    log('Saved a new signing key in the login Keychain as "' + service + '".');
  }
  if (!certificate) {
    certificate = createCertificate(repo.split('/')[1], key, command);
    mkdirSync(folder, { recursive: true });
    writeFileSync(file, certificate);
    log('Created apps/menubar/signing/release.pem.');
  }
  if (!new X509Certificate(certificate).checkPrivateKey(privateKey(key))) {
    throw new Error('The key in the Keychain does not belong to the committed certificate.');
  }
  writeFileSync(installer, readFileSync(installer, 'utf8')
    .replace(pin, "certificate='" + fingerprint(certificate) + "'"));
  if (!hasSecret) {
    if (command('gh', ['secret', 'set', secretName, '--repo', repo], { input: key }).status !== 0) {
      throw new Error('Could not store the key in GitHub Actions. Run this again.');
    }
    log('Stored the key as the GitHub Actions secret ' + secretName + '.');
  }
  log('Certificate ' + fingerprint(certificate) + ' signs every Mac release. ' +
    'Commit apps/menubar/signing/release.pem and scripts/install.sh. Never replace this certificate.');
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try { provision(); } catch (error) {
    console.error('Signing: ' + error.message);
    process.exitCode = 1;
  }
}
