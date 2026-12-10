/** Locate the shipped public instructions and their referenced documents. */
import fs from 'node:fs';
import path from 'node:path';

const packageRoot = path.resolve(import.meta.dirname, '..');
const checkoutRoot = path.resolve(packageRoot, '..', '..');

export function publicInstruction(name) {
  const file = path.join(checkoutRoot, name);
  if (fs.existsSync(file)) return { path: file, text: fs.readFileSync(file, 'utf8'), origin: 'checkout' };
  return { path: null, text: null, origin: 'absent' };
}

/** The node's skill copy comes from the same installed public document root. */
export function circularSkill() {
  return publicInstruction(path.join('skills', 'circular', 'SKILL.md'));
}

const REFERENCED_DOCUMENTS = Object.freeze([
  'QUICKSTART.md', 'README.md', 'reference/actors/', 'reference/combinators.md', 'DATA.md', 'VERSIONING.md',
]);

export function referencedDocuments(documentRoot, templatesRoot) {
  const rows = REFERENCED_DOCUMENTS.map(name => {
    const file = documentRoot === null ? null : path.join(documentRoot, name);
    return { name, path: file !== null && fs.existsSync(file) ? file : null };
  });
  rows.push({ name: 'templates/<name>/README.md', path: fs.existsSync(templatesRoot) ? path.join(templatesRoot, '<name>', 'README.md') : null });
  return rows;
}

