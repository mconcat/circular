import { scanRetiredNotes, sourceSpan } from './source-span.js';
export { sourceSpan } from './source-span.js';
import { makeDiagnostic, orderDiagnostics } from '@circular/generator/internal';
import { exceptionDiagnostic } from './exception-diagnostic.js';
import { bindingIdentifier, authoredModulePath } from '../../generator/src/declaration-names.js';
import { boundaryActorTypes, configReference } from "../../core/src/form-config.js";
import { constructorSyntax, isContainerSpelling } from '../../core/src/constructor-syntax.js';
import { collectTemplateFunctions, templateScopePlan } from './template-functions.js';
import ts from 'typescript';
import { lowerCallback, callbackSourceSegments } from './callback-expression.js';
import { collectExportSurface } from './export-surfaces.js';
import * as core from '@circular/core';
import * as exportsModule from '@circular/exports';
import { constructorConfig, combinatorConfig, constructorSpelling, COMBINATOR_NAMES } from '@circular/core/internal';

const prepared = new WeakMap();
export function isPreparedProgram(value) {
  const sealed = prepared.get(value);
  if (!sealed || value.executable.modules.size !== sealed.modules.size
    || value.source.entry !== sealed.entry || value.source.modules.size !== sealed.source.size) return false;
  for (const [path, bytes] of sealed.source) {
    const source = value.source.modules.get(path);
    const actual = typeof source === 'string' ? new TextEncoder().encode(source) : source;
    if (!(actual instanceof Uint8Array) || actual.length !== bytes.length || !actual.every((b, i) => b === bytes[i])) return false;
  }
  return sealed.literalBytes.every(([actual, bytes]) => actual.length === bytes.length && actual.every((byte, i) => byte === bytes[i]))
    && [...sealed.modules].every(([path, bytes]) => {
    const actual = value.executable.modules.get(path);
    return actual instanceof Uint8Array && actual.length === bytes.length && actual.every((byte, i) => byte === bytes[i]);
  });
}
function freezeMetadata(value, literalBytes = []) {
  if (value instanceof Uint8Array) { literalBytes.push([value, value.slice()]); return value; }
  if (value && typeof value === 'object' && !Object.isFrozen(value)) {
    for (const item of Object.values(value)) freezeMetadata(item, literalBytes);
    Object.freeze(value);
  }
  return value;
}
export function diagnostic(message, span = null, phase = 'Prepass', options = {}) {
  return makeDiagnostic(phase, message, span === null ? null : { kind: 'Source', span }, options);
}
export function authoringError(message, span = null, phase = 'Host', options = {}) {
  const error = new Error(message);
  error.circularDiagnostics = [diagnostic(message, span, phase, options)];
  return error;
}
const supported = new Set(['@circular/core', '@circular/exports', 'circular:current']);
const structuralReason = Object.freeze({
  surfaceStatement: 'Declare an export screen in one top-level statement, surface("name", defineExport({ ... })), with a literal name. The compacted log cannot represent nested, conditional, aliased, or computed surface() calls.',
  builderTree: 'Use defineExport({ ... }) with literal values and the published surface builders. The SDK reads this structure without running arbitrary JavaScript to build the export screen.',
});
const structuralImportReason = (local, { specifier, imported }) => {
  const subject = imported === null ? `${local} is the ${specifier} namespace` : `${imported}() is imported from ${specifier}`;
  return `${subject}. Use it only inside one top-level surface("name", defineExport({ ... })) statement. The prepass reads that statement without running it. Aliasing, passing, or calling ${local} elsewhere would execute the builder.`;
};
const CURRENT_NAMESPACE_EXPORTS = ['current', 'default'];
function isValueDeclaration(decl) {
  if (ts.isTypeOnlyImportOrExportDeclaration(decl)) return false;
  if (ts.isModuleDeclaration(decl)) return ts.getModuleInstanceState(decl) !== ts.ModuleInstanceState.NonInstantiated;
  return (ts.getMeaningFromDeclaration(decl) & ts.SemanticMeaning.Value) !== 0;
}
function isUnshadowedGlobal(node, name, file) {
  if (!file.locals) ts.bindSourceFile(file, { target: file.languageVersion });
  for (let prev = null, scope = node; scope; prev = scope, scope = scope.parent) {
    const local = scope.locals?.get(name);
    const symbol = local?.exportSymbol ?? local;
    if (symbol?.declarations?.some(decl => isValueDeclaration(decl)
      && (!scope.body || prev === scope.body || !ts.findAncestor(decl, ancestor => ancestor === scope.body)))) return false;
    if ((ts.isClassExpression(scope) || ts.isFunctionExpression(scope)) && scope.name?.text === name) return false;
  }
  return true;
}
function globalBuiltin(node, name, globalAt) {
  if (ts.isIdentifier(node)) return node.text === name && globalAt(node);
  return ts.isPropertyAccessExpression(node) && node.name.text === name
    && ts.isIdentifier(node.expression) && node.expression.text === 'globalThis' && globalAt(node.expression);
}
function literal(actor, file, globalAt, isRef = () => false) {
  const fail = () => { throw authoringError('authoring.prepass.config-not-literal', sourceSpan(file, actor.getStart(file), actor.end), 'Prepass'); };
  if (ts.isParenthesizedExpression(actor) || ts.isAsExpression(actor) || ts.isSatisfiesExpression(actor)) return literal(actor.expression, file, globalAt, isRef);
  if (ts.isCallExpression(actor) && isRef(actor.expression)) {
    if (actor.arguments.length === 1) return configReference(null);
    if (actor.arguments.length === 2) return configReference(null, literal(actor.arguments[1], file, globalAt));
    return fail();
  }
  if (ts.isStringLiteral(actor) || ts.isNoSubstitutionTemplateLiteral(actor)) return actor.text;
  if (ts.isNumericLiteral(actor)) return Number(actor.text);
  if (ts.isPropertyAccessExpression(actor) && globalBuiltin(actor.expression, 'Number', globalAt)
    && ['POSITIVE_INFINITY', 'NEGATIVE_INFINITY', 'NaN'].includes(actor.name.text)) {
    return Number[actor.name.text];
  }
  if (ts.isBigIntLiteral(actor)) return BigInt(actor.text.slice(0, -1));
  if (actor.kind === ts.SyntaxKind.NullKeyword) return null;
  if (actor.kind === ts.SyntaxKind.TrueKeyword) return true;
  if (actor.kind === ts.SyntaxKind.FalseKeyword) return false;
  if (ts.isPrefixUnaryExpression(actor) && [ts.SyntaxKind.MinusToken, ts.SyntaxKind.PlusToken].includes(actor.operator)) {
    const value = literal(actor.operand, file, globalAt);
    if (!['number', 'bigint'].includes(typeof value)) return fail();
    return actor.operator === ts.SyntaxKind.MinusToken ? -value : value;
  }
  if (ts.isNewExpression(actor) && globalBuiltin(actor.expression, 'Uint8Array', globalAt)
    && !actor.typeArguments?.length && actor.arguments?.length === 1 && ts.isArrayLiteralExpression(actor.arguments[0])) {
    const values = actor.arguments[0].elements.map(item => {
      if (!ts.isNumericLiteral(item)) return fail();
      const value = Number(item.text);
      if (!Number.isInteger(value) || value < 0 || value > 255) return fail();
      return value;
    });
    return new Uint8Array(values);
  }
  if (ts.isArrayLiteralExpression(actor)) return actor.elements.map(x => literal(x, file, globalAt, isRef));
  if (ts.isObjectLiteralExpression(actor)) {
    const pairs = actor.properties.map(p => {
      if (!ts.isPropertyAssignment(p)) return fail();
      if (ts.isComputedPropertyName(p.name)) {
        if (!ts.isStringLiteral(p.name.expression)) return fail();
        return [p.name.expression.text, literal(p.initializer, file, globalAt, isRef)];
      }
      return [p.name.text, literal(p.initializer, file, globalAt, isRef)];
    });
    if (new Set(pairs.map(x => x[0])).size !== pairs.length) return fail();
    return Object.fromEntries(pairs);
  }
  return fail();
}
const runtimePackages = Object.freeze({ '@circular/core': core, '@circular/exports': exportsModule });
function unexportedValueUses(bundle, excluded, invalidModules) {
  const refusals = [];
  for (const [path, text] of bundle.modules) {
    if (invalidModules.has(path)) continue;
    const file = ts.createSourceFile(path, text, ts.ScriptTarget.ES2022, true, ts.ScriptKind.TS);
    const skipped = node => (excluded.get(path) ?? []).some(span => {
      const start = file.getPositionOfLineAndCharacter(span.startLine - 1, span.startColumn - 1);
      const end = file.getPositionOfLineAndCharacter(span.endLine - 1, span.endColumn - 1);
      return node.getStart(file) >= start && node.end <= end;
    });
    const named = new Map(), namespaces = new Map(), found = [];
    for (const statement of file.statements) {
      if (skipped(statement) || !ts.isImportDeclaration(statement) || !Object.hasOwn(runtimePackages, statement.moduleSpecifier.text)) continue;
      const specifier = statement.moduleSpecifier.text, clause = statement.importClause;
      if (!clause?.namedBindings || clause.isTypeOnly) continue;
      if (ts.isNamespaceImport(clause.namedBindings)) namespaces.set(clause.namedBindings.name.text, specifier);
      else for (const entry of clause.namedBindings.elements) if (!entry.isTypeOnly) {
        named.set(entry.name.text, { specifier, at: entry.propertyName ?? entry.name, used: false });
      }
    }
    const walk = node => {
      if (skipped(node)) return;
      if (ts.isImportDeclaration(node) || ts.isInterfaceDeclaration(node) || ts.isTypeAliasDeclaration(node)
        || ts.isHeritageClause(node) && node.token === ts.SyntaxKind.ImplementsKeyword) return;
      if (ts.isExpressionWithTypeArguments(node)) return walk(node.expression);
      if (ts.isTypeNode(node)) return;
      const parent = node.parent;
      if (ts.isIdentifier(node) && named.has(node.text) && (ts.isShorthandPropertyAssignment(parent)
        || parent.name !== node && parent.propertyName !== node && parent.label !== node)) named.get(node.text).used = true;
      if ((ts.isPropertyAccessExpression(node) || ts.isElementAccessExpression(node) && ts.isStringLiteralLike(node.argumentExpression))
        && ts.isIdentifier(node.expression) && namespaces.has(node.expression.text)) {
        const member = ts.isPropertyAccessExpression(node) ? node.name : node.argumentExpression;
        found.push({ at: member, name: member.text, specifier: namespaces.get(node.expression.text) });
      }
      ts.forEachChild(node, walk);
    };
    walk(file);
    for (const { specifier, at, used } of named.values()) if (used) found.push({ at, name: at.text, specifier });
    for (const { at, name, specifier } of found.sort((a, b) => a.at.getStart(file) - b.at.getStart(file))) {
      const module = runtimePackages[specifier];
      if (Object.hasOwn(module, name)) continue;
      refusals.push(diagnostic('authoring.prepass.import-provenance', sourceSpan(file, at.getStart(file), at.end), 'Prepass', {
        args: [`${name} is not exported by ${specifier}; it exports ${Object.keys(module).sort().join(', ')}`],
      }));
    }
  }
  return refusals;
}
/** The pinned TS parser builds metadata and inserts range-preserving wrappers, never a Plan. */
export function semanticPrepass(bundle, profile, options = {}) {
  const diagnostics = [], modules = new Map(), bindings = [], calls = [], imports = [], forwardReferences = [], segments = [], surfaces = [];
  const originalBundle = bundle;
  let templateCollection, decodedBundle;
  const excluded = new Map(), invalidModules = new Set();
  const bundlePlace = module => module === undefined ? null : { kind: 'Bundle', module, specifier: null };
  const failAt = (message, primary = null, args = []) => {
    const error = new Error(message);
    error.circularDiagnostics = [makeDiagnostic('Prepass', message, primary, { args })];
    throw error;
  };
  const rejectedResult = (includeProvenance = true) => {
    const remapped = diagnostics.map(detail => templateCollection && detail.primary?.kind === 'Source'
      ? makeDiagnostic(detail.phase, detail.message,
        { kind: 'Source', span: templateCollection.remap(detail.primary.span) }, detail) : detail);
    const provenance = includeProvenance && decodedBundle ? unexportedValueUses(decodedBundle, excluded, invalidModules) : [];
    return { status: 'rejected', diagnostics: orderDiagnostics([...remapped, ...provenance], originalBundle?.entry) };
  };
  try {
    if (ts.version !== '5.9.3') failAt('authoring.prepass.parser-mismatch');
    if (options.maximumDepth !== undefined && (!Number.isSafeInteger(options.maximumDepth) || options.maximumDepth < 0 || options.maximumDepth > 64)) failAt('authoring.prepass.depth-ceiling-invalid');
    if (!(bundle?.modules instanceof Map) || typeof bundle.entry !== 'string'
      || [...bundle.modules].some(([path, value]) => typeof path !== 'string' || typeof value !== 'string' && !(value instanceof Uint8Array))) failAt('authoring.prepass.invalid-bundle');
    if (!bundle.modules.has(bundle.entry)) failAt('authoring.prepass.bundle-entry-missing', bundlePlace(bundle.entry));
    const decoded = new Map();
    for (const [path, bytes] of bundle.modules) {
      try { decoded.set(path, typeof bytes === 'string' ? bytes : new TextDecoder('utf-8', { fatal: true }).decode(bytes)); }
      catch (error) {
        if (error?.code !== 'ERR_ENCODING_INVALID_ENCODED_DATA') throw error;
        diagnostics.push(makeDiagnostic('Prepass', 'authoring.prepass.bundle-not-utf8', bundlePlace(path)));
      }
    }
    if (diagnostics.length) return rejectedResult();
    decodedBundle = { entry: bundle.entry, modules: decoded };
    const authoredFiles = new Map();
    for (const [path, text] of decoded) {
      const file = ts.createSourceFile(path, text, ts.ScriptTarget.ES2022, true, ts.ScriptKind.TS);
      authoredFiles.set(path, file);
      if (!file.parseDiagnostics.length) continue;
      invalidModules.add(path);
      const first = file.parseDiagnostics[0];
      const primary = first.start === undefined ? bundlePlace(path)
        : { kind: 'Source', span: sourceSpan(file, first.start, first.start + (first.length ?? 0)) };
      diagnostics.push(makeDiagnostic('Prepass', 'authoring.prepass.invalid-syntax', primary, {
        args: [ts.flattenDiagnosticMessageText(first.messageText, '\n')],
      }));
    }
    templateCollection = collectTemplateFunctions(decodedBundle, (message, path, actor, args = []) => {
      if (invalidModules.has(path)) {
        const error = new Error(message); error.circularDiagnostics = []; throw error;
      }
      const file = ts.createSourceFile(path, decoded.get(path), ts.ScriptTarget.ES2022, true);
      failAt(message, actor ? { kind: 'Source', span: sourceSpan(file, actor.getStart(), actor.end) } : bundlePlace(path), args);
    }, invalidModules);
    bundle = templateCollection?.bundle ?? decodedBundle;
    for (const [path, text] of bundle.modules) {
      if (invalidModules.has(path)) continue;
      const original = authoredFiles.get(path);
      const file = original?.text === text ? original : ts.createSourceFile(path, text, ts.ScriptTarget.ES2022, true, ts.ScriptKind.TS);
      const span = actor => sourceSpan(file, actor.getStart(file), actor.end);
      const reject = (message, actor = file, args = []) => {
        throw authoringError(message, span(actor), 'Prepass', { args });
      };
      const rejectedStatements = new Set(), failedNames = new Map();
      const unknownNames = new Set(templateCollection?.undecided?.get(path)), unboundExports = new Set();
      const declaredNames = statement => {
        const names = [];
        const binding = node => {
          if (ts.isIdentifier(node)) names.push(node.text);
          else for (const element of node.elements) if (ts.isBindingElement(element)) binding(element.name);
        };
        if (ts.isVariableStatement(statement)) for (const decl of statement.declarationList.declarations) binding(decl.name);
        else if (ts.isImportDeclaration(statement)) {
          const clause = statement.importClause;
          if (clause?.name) binding(clause.name);
          const named = clause?.namedBindings;
          if (named && ts.isNamespaceImport(named)) binding(named.name);
          else if (named) for (const entry of named.elements) binding(entry.name);
        } else if (statement.name && ts.isIdentifier(statement.name)) binding(statement.name);
        return names;
      };
      const globalAt = node => {
        if (!isUnshadowedGlobal(node, node.text, file)) return false;
        if (file === original) return true;
        const origin = templateCollection.remap(span(node));
        const authored = authoredFiles.get(origin.source);
        const start = authored.getPositionOfLineAndCharacter(origin.startLine - 1, origin.startColumn - 1);
        return isUnshadowedGlobal(ts.getTokenAtPosition(authored, start), node.text, authored);
      };
      const exclude = statement => {
        rejectedStatements.add(statement);
        for (const name of declaredNames(statement)) failedNames.set(name, statement.end);
        if (ts.isExportDeclaration(statement) && !statement.moduleSpecifier && statement.exportClause
          && ts.isNamedExports(statement.exportClause)) {
          for (const entry of statement.exportClause.elements) unboundExports.add((entry.propertyName ?? entry.name).text);
        }
        const original = templateCollection ? templateCollection.remap(span(statement)) : span(statement);
        if (!excluded.has(original.source)) excluded.set(original.source, []);
        excluded.get(original.source).push(original);
      };
      const inspect = (statement, visit) => {
        if (rejectedStatements.has(statement)) return;
        let dependent = declaredNames(statement).some(name => unknownNames.has(name));
        const references = node => {
          if (ts.isTypeNode(node)) return;
          const parent = node.parent;
          const read = ts.isIdentifier(node) && (ts.isShorthandPropertyAssignment(parent)
            || parent.name !== node && parent.propertyName !== node && parent.label !== node);
          const listed = ts.isIdentifier(node) && ts.isExportSpecifier(parent) && (parent.propertyName ?? parent.name) === node;
          if (read && failedNames.has(node.text) && failedNames.get(node.text) <= statement.pos
            || (read || listed) && unknownNames.has(node.text)) dependent = true;
          ts.forEachChild(node, references);
        };
        references(statement);
        if (dependent) { exclude(statement); return; }
        try { visit(); }
        catch (error) {
          if (!Array.isArray(error?.circularDiagnostics)) throw error;
          diagnostics.push(...error.circularDiagnostics);
          exclude(statement);
        }
      };
      scanRetiredNotes(file, (start, end, args) => {
        diagnostics.push(diagnostic('authoring.prepass.note-not-installed', sourceSpan(file, start, end), 'Prepass', { args }));
      });
      const exportAliases = new Map(), exportNamespaces = new Set();
      const structuralImports = new Map();
      const aliases = new Map(), namespaces = new Set(), exported = new Map(), exportNames = new Map(), currentBindings = new Set();
      const currentNamespaces = new Set();
      for (const statement of file.statements) inspect(statement, () => {
        if (ts.isImportDeclaration(statement)) {
          const specifier = statement.moduleSpecifier.text;
          if (!supported.has(specifier)) reject('authoring.prepass.import-provenance', statement.moduleSpecifier);
          const clause = statement.importClause;
          if (clause?.name && specifier !== 'circular:current') reject('authoring.prepass.import-provenance', clause);
          const named = clause?.namedBindings;
          const names = specifier === 'circular:current' && named && ts.isNamedImports(named) && !clause.isTypeOnly
            ? named.elements.filter(entry => !entry.isTypeOnly && !CURRENT_NAMESPACE_EXPORTS.includes((entry.propertyName ?? entry.name).text))
              .map(entry => ({ name: (entry.propertyName ?? entry.name).text, origin: span(entry) })) : [];
          imports.push({ module: path, specifier, origin: span(statement.moduleSpecifier), ...(names.length ? { names } : {}) });
          if (specifier === 'circular:current' && named && ts.isNamedImports(named)) {
            for (const entry of named.elements) {
              if (CURRENT_NAMESPACE_EXPORTS.includes((entry.propertyName ?? entry.name).text)) currentNamespaces.add(entry.name.text);
              else currentBindings.add(entry.name.text);
            }
          }
          if (specifier === 'circular:current') {
            if (clause?.name) currentNamespaces.add(clause.name.text);
            if (named && ts.isNamespaceImport(named)) currentNamespaces.add(named.name.text);
          }
          if (specifier === '@circular/exports' && named) {
            if (ts.isNamespaceImport(named)) exportNamespaces.add(named.name.text);
            else for (const entry of named.elements) exportAliases.set(entry.name.text, (entry.propertyName ?? entry.name).text);
          }
          if (specifier === '@circular/exports' && named) {
            if (ts.isNamespaceImport(named)) structuralImports.set(named.name.text, { specifier, imported: null });
            else for (const entry of named.elements) {
              structuralImports.set(entry.name.text, { specifier, imported: (entry.propertyName ?? entry.name).text });
            }
          }
          if (specifier !== 'circular:current' && named) {
            if (ts.isNamespaceImport(named)) namespaces.add(named.name.text);
            else for (const entry of named.elements) aliases.set(entry.name.text, (entry.propertyName ?? entry.name).text);
          }
        }
        if (ts.isExportAssignment(statement) || statement.modifiers?.some(x => x.kind === ts.SyntaxKind.DefaultKeyword)) reject('authoring.prepass.invalid-binding', statement);
      });
      const locals = new Map(file.statements.filter(ts.isVariableStatement).flatMap(statement =>
        [...statement.declarationList.declarations].map(decl => [decl.name.text, { decl, statement }])));
      const bindExport = (found, name, node) => {
        const decl = found?.decl;
        if (!decl || !ts.isIdentifier(decl.name) || !bindingIdentifier(decl.name.getText(file)) || !decl.initializer
          || !(found.statement.declarationList.flags & (ts.NodeFlags.Let | ts.NodeFlags.Const))) reject('authoring.prepass.invalid-binding', node);
        if (exported.has(decl.name.text) || [...exportNames.values()].includes(name)) reject('authoring.prepass.duplicate-binding', node);
        exported.set(decl.name.text, decl);
        exportNames.set(decl.name.text, name);
      };
      for (const statement of file.statements) inspect(statement, () => {
        if (ts.isVariableStatement(statement) && statement.modifiers?.some(x => x.kind === ts.SyntaxKind.ExportKeyword)) {
          for (const decl of statement.declarationList.declarations) bindExport({ decl, statement }, decl.name.text, decl);
        }
        if (ts.isExportDeclaration(statement)) {
          if (statement.moduleSpecifier || statement.isTypeOnly || !statement.exportClause || !ts.isNamedExports(statement.exportClause)) reject('authoring.prepass.invalid-binding', statement);
          for (const entry of statement.exportClause.elements) {
            if (entry.isTypeOnly || !ts.isIdentifier(entry.propertyName ?? entry.name)) reject('authoring.prepass.invalid-binding', entry);
            bindExport(locals.get((entry.propertyName ?? entry.name).text), entry.name.text, entry);
          }
        }
      });
      for (const name of unboundExports) if (locals.has(name) && !exported.has(name)) unknownNames.add(name);
      const insertions = new Map(), replacements = [], loweredCallbacks = new Map();
      const callbackReject = (part, reason) => reject('authoring.prepass.config-not-literal', part, [reason]);
      const insert = (at, value) => insertions.set(at, (insertions.get(at) ?? '') + value);
      let activeBinding = null, inConfigReference = false;
      const pendingAliases = new Set();
      function pendingExpression(actor) {
        if (ts.isParenthesizedExpression(actor) || ts.isAsExpression(actor) || ts.isSatisfiesExpression(actor) || ts.isNonNullExpression(actor)) return pendingExpression(actor.expression);
        return ts.isIdentifier(actor) ? pendingAliases.has(actor.text)
          : ts.isCallExpression(actor) && ts.isPropertyAccessExpression(actor.expression) && COMBINATOR_NAMES.includes(actor.expression.name.text);
      }
      const exportImport = expr => ts.isIdentifier(expr) ? exportAliases.get(expr.text)
        : ts.isPropertyAccessExpression(expr) && ts.isIdentifier(expr.expression) && exportNamespaces.has(expr.expression.text) ? expr.name.text : null;
      const currentNamespaceBinding = expr => ts.isIdentifier(expr) && currentNamespaces.has(expr.text);
      const namespaceUseReject = (part, attempted) => reject('authoring.current.namespace-use-not-supported', part,
        [`circular:current reads from one fixed snapshot and does not support ${attempted}. It does not follow the commit feed. Take another complete snapshot to read newer state.`]);
      function visit(actor) {
        if (ts.isCallExpression(actor) && exportImport(actor.expression) === 'surface') {
          if (!ts.isExpressionStatement(actor.parent) || actor.parent.parent !== file || actor.arguments.length !== 2 || !ts.isStringLiteral(actor.arguments[0])) reject('authoring.prepass.structural-not-installed', actor, [structuralReason.surfaceStatement]);
          const name = actor.arguments[0].text;
          let value;
          try { value = collectExportSurface(actor.arguments[1], exportImport, n => reject('authoring.prepass.structural-not-installed', n, [structuralReason.builderTree])); }
          catch (error) { if (error.circularDiagnostics) throw error; reject('authoring.prepass.structural-not-installed', actor, [structuralReason.builderTree]); }
          const id = surfaces.length;
          surfaces.push({ module: path, name, value, origin: span(actor) });
          replacements.push({ start: actor.getStart(file), end: actor.end, text: `__circular.surface(${id})` });
          return;
        }
        if (ts.isIdentifier(actor) && actor.text === '__circular') reject('authoring.prepass.reserved-instrumentation', actor);
        if (ts.isForOfStatement(actor) && currentNamespaceBinding(actor.expression)) namespaceUseReject(actor, actor.awaitModifier ? 'for await iteration' : 'for of iteration');
        if (ts.isIdentifier(actor) && currentNamespaces.has(actor.text)
          && !((ts.isPropertyAccessExpression(actor.parent) || ts.isElementAccessExpression(actor.parent)) && actor.parent.expression === actor)) {
          namespaceUseReject(actor, `${actor.text} as a value`);
        }
        if (ts.isIdentifier(actor) && structuralImports.has(actor.text)
          && !((ts.isPropertyAccessExpression(actor.parent) || ts.isPropertyAssignment(actor.parent)) && actor.parent.name === actor)) {
          reject('authoring.prepass.structural-not-installed', actor, [structuralImportReason(actor.text, structuralImports.get(actor.text))]);
        }
        if (ts.isImportEqualsDeclaration(actor)) reject('authoring.prepass.import-provenance', actor);
        if (ts.isAwaitExpression(actor)) reject('authoring.prepass.top-level-await', actor);
        if (loweredCallbacks.has(actor)) return;
        if (ts.isArrowFunction(actor) || ts.isFunctionExpression(actor)) callbackReject(actor, 'semanticPrepass compiles callbacks only in map, filter, or alert expression arguments. Use a CEL string elsewhere.');
        if (ts.isCallExpression(actor)) {
          if (actor.expression.kind === ts.SyntaxKind.ImportKeyword) reject('authoring.prepass.dynamic-import', actor);
          const expr = actor.expression;
          let spelling;
          if (ts.isIdentifier(expr)) spelling = aliases.get(expr.text);
          else if (ts.isPropertyAccessExpression(expr) || ts.isElementAccessExpression(expr) && ts.isStringLiteral(expr.argumentExpression)) {
            const name = ts.isPropertyAccessExpression(expr) ? expr.name.text : expr.argumentExpression.text;
            if (ts.isIdentifier(expr.expression) && namespaces.has(expr.expression.text)) spelling = name;
            else if (constructorSpelling(core[name]) || COMBINATOR_NAMES.includes(name)) spelling = name;
          }
          if (spelling === 'ref') {
            const previous = inConfigReference;
            inConfigReference = true;
            ts.forEachChild(actor, visit);
            inConfigReference = previous;
            return;
          }
          const propertyCall = ts.isPropertyAccessExpression(expr) || ts.isElementAccessExpression(expr) && ts.isStringLiteral(expr.argumentExpression);
          const method = ts.isPropertyAccessExpression(expr) ? expr.name.text
            : propertyCall ? expr.argumentExpression.text : spelling;
          if (['declareActor', 'declareEdge', 'declareScope'].includes(method)) reject('authoring.prepass.normalized-structure-not-supported', actor);
          if (method === 'mount' && propertyCall
            && !(ts.isIdentifier(expr.expression) && namespaces.has(expr.expression.text))) {
            if (actor.arguments[0] && !ts.isStringLiteral(actor.arguments[0])
              || actor.arguments[1] && !ts.isStringLiteral(actor.arguments[1])) {
              reject('authoring.prepass.config-not-literal', actor);
            }
            let receiver = expr.expression;
            while (ts.isPropertyAccessExpression(receiver) || ts.isElementAccessExpression(receiver)) {
              if (ts.isElementAccessExpression(receiver) && !ts.isStringLiteral(receiver.argumentExpression)) reject('authoring.prepass.mount-receiver', receiver);
              receiver = receiver.expression;
            }
            if (!ts.isIdentifier(receiver) || !currentBindings.has(receiver.text) &&
              (!exported.has(receiver.text) || exported.get(receiver.text).end >= actor.getStart(file)
                || bindings.find(b => b.module === path && b.name === exportNames.get(receiver.text))?.call === undefined)) {
              reject('authoring.prepass.mount-receiver', expr.expression);
            }
          }
          const id = calls.length;
          const call = { id, module: path, origin: span(actor), binding: exportNames.get(activeBinding) ?? null, spelling: null };
          calls.push(call);
          const combinator = COMBINATOR_NAMES.includes(spelling);
          const canonical = constructorSpelling(core[spelling]);
          if (canonical) spelling = canonical;
          if (combinator) {
            if (activeBinding && exported.get(activeBinding).initializer === actor) reject('authoring.prepass.combinator-not-a-binding', actor, ['A preprocessing step runs at the receiving inlet. To reuse a chain, assign it to a non-exported const. The chain cannot be used as an actor.']);
          }
          const rejectUnbound = () => {
            const declaration = ts.findAncestor(actor, ts.isVariableDeclaration);
            reject('authoring.prepass.unbound-actor', actor, [declaration?.name.getText(file) ?? expr.getText(file)]);
          };
          if (spelling === 'note') {
            const binding = bindings.find(x => x.module === path && x.name === exportNames.get(activeBinding));
            if (!binding || binding.call !== undefined) rejectUnbound();
            if (actor.arguments.length !== 1 || !ts.isObjectLiteralExpression(actor.arguments[0])) reject('authoring.prepass.invalid-note', actor);
            const names = actor.arguments[0].properties.map(p => p.name?.text);
            if (new Set(names).size !== names.length) reject('authoring.prepass.invalid-note', actor);
            call.annotation = true;
            binding.call = id;
          }
          if (canonical || combinator) {
            if (!combinator && (!activeBinding || bindings.find(x => x.module === path && x.name === exportNames.get(activeBinding))?.call !== undefined)) rejectUnbound();
            call.spelling = combinator ? null : spelling;
            if (combinator) call.combinator = spelling;
            call.actorType = boundaryActorTypes[spelling] ?? spelling;
            const syntax = constructorSyntax(spelling);
            for (const [index, arg] of actor.arguments.entries()) {
              let expression = arg;
              while (ts.isParenthesizedExpression(expression) || ts.isAsExpression(expression) || ts.isSatisfiesExpression(expression)) expression = expression.expression;
              if (!ts.isArrowFunction(expression) && !ts.isFunctionExpression(expression)) continue;
              if (index !== 0 || !syntax.expressionKey) {
                callbackReject(arg, 'this argument is not a dataflow expression; use the declared configuration shape');
              }
              const cel = lowerCallback(expression, callbackReject);
              loweredCallbacks.set(arg, cel);
              replacements.push({ start: arg.getStart(file), end: arg.end, text: JSON.stringify(cel), original: span(expression.body) });
            }
            const { configCount } = syntax;
            call.configOrigin = span(actor.arguments[0] ?? actor);
            const wiring = actor.arguments[configCount];
            if (wiring && ts.isObjectLiteralExpression(wiring)) {
              const names = wiring.properties.filter(p => !ts.isSpreadAssignment(p) && !ts.isComputedPropertyName(p.name)).map(p => p.name.text);
              if (new Set(names).size !== names.length) reject('CIRCULAR_INPUT_BINDING_DUPLICATE', wiring);
            }
            let args;
            try { args = actor.arguments.slice(0, configCount).map(x => loweredCallbacks.has(x) ? loweredCallbacks.get(x) : literal(x, file, globalAt,
              expr => ts.isIdentifier(expr) ? aliases.get(expr.text) === 'ref'
                : ts.isPropertyAccessExpression(expr) && ts.isIdentifier(expr.expression) && namespaces.has(expr.expression.text) && expr.name.text === 'ref')); }
            catch (error) {
              if (call.actorType === 'replicator') reject('authoring.prepass.replicator-policy', actor);
              throw error;
            }
            try {
              const resolved = (combinator ? combinatorConfig : constructorConfig)(spelling, args);
              call.config = resolved.config;
              call.hasConfigRefs = resolved.configRefs.length !== 0;
            } catch (error) { reject(error.code, actor, [error.message]); }
            const literalConfig = call.config !== null && typeof call.config === 'object' && !Array.isArray(call.config);
            if (isContainerSpelling(call.actorType) && (call.actorType === 'replicator' || literalConfig && Object.hasOwn(call.config, 'template'))) {
              if (typeof call.config?.template !== 'string') reject('authoring.prepass.boundary-field-not-carried', actor);
              call.authoredConfig = call.config;
            } else if (spelling === 'pipeline_actor') {
              call.authoredConfig = call.config;
              if (!call.config || typeof call.config !== 'object' || Array.isArray(call.config)
                || Object.keys(call.config).some(key => !['source', 'in', 'out'].includes(key))) reject('authoring.prepass.boundary-field-not-carried', actor);
              if (typeof call.config.source !== 'string') reject('authoring.prepass.bundle-path-outside', actor);
              for (const direction of ['in', 'out']) {
                const names = call.config[direction];
                if (!Array.isArray(names) || names.some(name => typeof name !== 'string' || !name.length)) reject('authoring.prepass.boundary-field-not-carried', actor);
                if (new Set(names).size !== names.length) reject('authoring.prepass.boundary-duplicate-topic', actor);
              }
              call.childModule = call.config.source;
              call.config = null;
            } else if (Object.hasOwn(boundaryActorTypes, spelling)) {
              call.authoredConfig = call.config;
            }
            const binding = bindings.find(x => x.module === path && x.name === exportNames.get(activeBinding));
            if (!combinator) binding.call = id;
          }
          insert(actor.getStart(file), `__circular.call(${id},()=> (`);
          ts.forEachChild(actor, visit);
          insert(actor.end, '))');
          return;
        }
        if (ts.isIdentifier(actor) && exported.has(actor.text)
          && (actor.getStart(file) < exported.get(actor.text).getStart(file) || inConfigReference && actor.text === activeBinding)
          && !((ts.isPropertyAccessExpression(actor.parent) || ts.isPropertyAssignment(actor.parent)) && actor.parent.name === actor)) {
          forwardReferences.push({ module: path, binding: exportNames.get(actor.text), origin: span(actor) });
          replacements.push({ start: actor.getStart(file), end: actor.end, text: `__circular.forward(${JSON.stringify(exportNames.get(actor.text))})` });
        }
        ts.forEachChild(actor, visit);
      }
      for (const [name, decl] of exported) bindings.push({ module: path, name: exportNames.get(name), origin: span(decl) });
      for (const statement of file.statements) inspect(statement, () => {
        if (ts.isImportDeclaration(statement) || ts.isExportDeclaration(statement)) return;
        activeBinding = null; inConfigReference = false;
        if (ts.isVariableStatement(statement)) {
          for (const decl of statement.declarationList.declarations) {
            activeBinding = exported.get(decl.name.text) === decl ? decl.name.text : null;
            if (decl.initializer) {
              if (pendingExpression(decl.initializer)) {
                if (activeBinding || !(statement.declarationList.flags & ts.NodeFlags.Const)) reject('authoring.prepass.combinator-not-a-binding', decl, ['A preprocessing step runs at the receiving inlet. To reuse a chain, assign it to a non-exported const. The chain cannot be used as an actor.']);
                pendingAliases.add(decl.name.text);
              }
              if (activeBinding) insert(decl.initializer.getStart(file), `__circular.bind(${JSON.stringify(exportNames.get(activeBinding))},()=> (`);
              visit(decl.initializer);
              if (activeBinding) insert(decl.initializer.end, '))');
            }
          }
          activeBinding = null;
        } else visit(statement);
      });
      let executable = '', offset = 0;
      const replacementAt = new Map(replacements.map(x => [x.start, x]));
      while (offset <= text.length) {
        executable += insertions.get(offset) ?? '';
        if (offset === text.length) break;
        const replacement = replacementAt.get(offset);
        if (replacement) {
          const generatedStart = executable.length;
          executable += replacement.text;
          if (replacement.original) segments.push({ path, generatedStart, generatedEnd: executable.length, original: replacement.original, transformed: true });
          offset = replacement.end; continue;
        }
        const start = offset;
        do { offset++; } while (offset < text.length && !insertions.has(offset) && !replacementAt.has(offset));
        const generatedStart = executable.length;
        executable += text.slice(start, offset);
        segments.push({ path, generatedStart, generatedEnd: executable.length, original: sourceSpan(file, start, offset) });
      }
      const generatedFile = ts.createSourceFile(path, executable, ts.ScriptTarget.ES2022, true);
      for (const segment of segments.filter(x => x.path === path)) segment.generated = sourceSpan(generatedFile, segment.generatedStart, segment.generatedEnd);
      modules.set(path, new TextEncoder().encode(executable));
    }
    let dependencies = [], scopePlan = [];
    if (diagnostics.length) return rejectedResult();
    const fail = (message, call, module) => failAt(message,
      call?.origin ? { kind: 'Source', span: call.origin } : bundlePlace(module));
    const validPath = authoredModulePath;
    for (const path of modules.keys()) if (path !== bundle.entry && !validPath(path)) fail('authoring.prepass.bundle-path-outside', null, path);
    const visiting = new Set(), visited = new Set();
    const walk = (module, scope, container = null) => {
      if (visiting.has(module)) fail('authoring.prepass.bundle-cycle', container, module);
      if (visited.has(module)) fail('authoring.prepass.bundle-multiple-parents', container, module);
      if (scope.length > (options.maximumDepth ?? 64)) fail('authoring.prepass.bundle-depth-exceeded', container, module);
      visiting.add(module); visited.add(module);
      const plan = { module, scope, role: 'Concrete', container: container?.id ?? null, boundaries: [] };
      scopePlan.push(plan);
      const localCalls = calls.filter(c => c.module === module && c.spelling);
      for (const call of localCalls) call.scope = scope;
      const isProjected = call => Object.hasOwn(boundaryActorTypes, call.spelling);
      const projectedCalls = localCalls.filter(isProjected);
      if (!container && projectedCalls.length) fail('authoring.prepass.boundary-counterpart-missing', projectedCalls[0]);
      if (container) {
        for (const [direction, type] of [['in', 'input'], ['out', 'output']]) {
          const children = localCalls.filter(c => c.actorType === type);
          const projected = children.filter(isProjected);
          const topics = projected.map(c => c.config.label), names = container.authoredConfig[direction];
          if (new Set(topics).size !== topics.length) fail('authoring.prepass.boundary-duplicate-topic', projected[0]);
          if (topics.some(topic => !names.includes(topic)) || names.some(name => !topics.includes(name))) {
            const opposite = projectedCalls.filter(c => c.actorType !== type).map(c => c.config.label);
            fail(names.some(name => opposite.includes(name)) ? 'authoring.prepass.boundary-direction-mismatch'
              : 'authoring.prepass.boundary-counterpart-missing', container);
          }
          plan.boundaries.push(...children.map(c => ({ call: c.id, direction, topic: c.config?.label })));
        }
      }
      for (const call of localCalls.filter(c => c.childModule)) {
        const child = call.childModule;
        if (visiting.has(child)) fail('authoring.prepass.bundle-cycle', call);
        if (!validPath(child)) fail('authoring.prepass.bundle-path-outside', call);
        if (!modules.has(child)) fail('authoring.prepass.bundle-module-missing', call);
        if (options.moduleResolver) {
          const resolved = options.moduleResolver.resolve(bundle, { referrer: module, specifier: child });
          if (resolved.status !== 'complete') fail('authoring.prepass.bundle-module-missing', call);
          const bytes = value => typeof value === 'string' ? new TextEncoder().encode(value) : value;
          const expected = bytes(bundle.modules.get(child)), actual = bytes(resolved.value.bytes);
          if (resolved.value.path !== child || actual.length !== expected.length || !actual.every((b, i) => b === expected[i])) fail('authoring.prepass.bundle-digest-mismatch', call);
        }
        const childScope = [...scope, { name: call.binding }];
        dependencies.push({ referrer: module, origin: call.origin, resolved: child });
        walk(child, childScope, call);
      }
      visiting.delete(module);
    };
    walk(bundle.entry, []);
    if (templateCollection) {
      const planned = templateScopePlan(bundle, templateCollection.templates, calls, fail, options.maximumDepth, [...visited]);
      scopePlan.push(...planned.scopePlan);
      dependencies.push(...planned.dependencies);
    }
    const reached = new Set([...visited, ...(templateCollection?.templates ?? []).map(template => template.module)]);
    for (const module of modules.keys()) if (!reached.has(module)) {
      diagnostics.push(makeDiagnostic('Prepass', 'authoring.prepass.bundle-module-unreachable', bundlePlace(module), {
        args: [`No reachable scope or collected template uses ${module}`],
      }));
    }
    const rejected = rejectedResult();
    if (rejected.diagnostics.length) return rejected;
    if (templateCollection) {
      for (const entries of [calls, bindings, imports, forwardReferences, surfaces, dependencies]) {
        for (const entry of entries) if (entry.origin) entry.origin = templateCollection.remap(entry.origin);
      }
      for (const call of calls) if (call.configOrigin) call.configOrigin = templateCollection.remap(call.configOrigin);
      for (const name of imports.flatMap(entry => entry.names ?? [])) name.origin = templateCollection.remap(name.origin);
      for (const segment of segments) segment.original = templateCollection.remap(segment.original);
    }
    const result = Object.freeze({ source: originalBundle, templates: templateCollection?.templates ?? null, executable: { entry: bundle.entry, modules }, profile,
      sourceMap: { segments: segments.map(({ generated, original, transformed }) => {
        const segment = { generated, original };
        if (transformed) callbackSourceSegments.add(segment);
        return segment;
      }) }, dependencies, scopePlan,
      bindings, calls, imports, forwardReferences, surfaces });
    const literalBytes = [];
    freezeMetadata(result.templates); freezeMetadata(result.dependencies); freezeMetadata(result.scopePlan);
    freezeMetadata(result.calls, literalBytes); freezeMetadata(result.bindings); freezeMetadata(result.imports);
    freezeMetadata(result.surfaces); freezeMetadata(result.forwardReferences); freezeMetadata(result.sourceMap);
    Object.freeze(result.executable);
    prepared.set(result, { entry: bundle.entry, source: new Map([...originalBundle.modules].map(([path, source]) => [path, typeof source === 'string' ? new TextEncoder().encode(source) : source.slice()])), modules: new Map([...modules].map(([path, bytes]) => [path, bytes.slice()])), literalBytes });
    return { status: 'complete', value: result, diagnostics: orderDiagnostics(diagnostics, originalBundle.entry) };
  } catch (error) {
    if (Array.isArray(error?.circularDiagnostics)) {
      diagnostics.push(...error.circularDiagnostics);
      return rejectedResult();
    }
    diagnostics.push(exceptionDiagnostic(makeDiagnostic('Host', 'authoring.host.adapter-failed'), error));
    return rejectedResult(false);
  }
}
