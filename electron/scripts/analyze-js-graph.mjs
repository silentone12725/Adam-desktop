#!/usr/bin/env node
// analyze-js-graph.mjs — maps the top-level structure of a large JS file: every top-level
// function/const/let/class, its line span, and which other top-level names it references
// (a dependency graph), correlated with the file's own "// ── Section ──" banner comments.
//
// Built for splitting monolithic injected-bundle files (electron/src/engine-playback.js is
// 12k+ lines and cannot be `import`ed or run standalone, so static analysis is how you find
// safe extraction boundaries before moving anything). Nothing here is Adam-specific — point
// it at any single JS file.
//
// Usage:
//   node electron/scripts/analyze-js-graph.mjs <file.js> [--section <title substring>] [--json]
//
// Output (default): a human-readable report —
//   - every top-level entity, its line span, in-degree (how many other entities reference it)
//     and out-degree (how many other top-level entities it references)
//   - the same entities grouped under the file's own "// ── Title ──" banner comments
//   - cross-section reference counts, so you can see which sections are tightly coupled
//     (share a lot of module-level state) vs. cleanly separable
//
// --section <text>  restrict the per-entity listing to one section (substring match on title)
// --json            emit the raw { entities, sections } data instead of the text report
//
// Caveat: this is a heuristic over identifier names, not real scope resolution — a local
// variable that happens to share a name with a top-level one looks like a reference. Good
// enough to plan a split; always read the actual code before moving it.
import { readFileSync } from 'node:fs';
import * as acorn from 'acorn';

const args = process.argv.slice(2);
const filePath = args.find(a => !a.startsWith('--'));
const sectionFilter = args.includes('--section') ? args[args.indexOf('--section') + 1] : null;
const asJson = args.includes('--json');

if (!filePath) {
    console.error('usage: node electron/scripts/analyze-js-graph.mjs <file.js> [--section <title>] [--json]');
    process.exit(1);
}

const src = readFileSync(filePath, 'utf8');
const lines = src.split('\n');
const ast = acorn.parse(src, { ecmaVersion: 'latest', sourceType: 'module', locations: true });

// Generic recursive AST walker (no acorn-walk dependency: every node's own enumerable
// properties are followed, skipping position/range bookkeeping fields).
function walk(node, visit, parent) {
    if (!node || typeof node.type !== 'string') return;
    visit(node, parent);
    for (const key in node) {
        if (key === 'loc' || key === 'start' || key === 'end' || key === 'range') continue;
        const val = node[key];
        if (Array.isArray(val)) {
            for (const item of val) if (item && typeof item === 'object' && typeof item.type === 'string') walk(item, visit, node);
        } else if (val && typeof val === 'object' && typeof val.type === 'string') {
            walk(val, visit, node);
        }
    }
}

// ── section banners: "// ── Title ──" (or a bare "// ───" divider) at column 0 ──
const sections = [];
lines.forEach((l, i) => {
    const m = /^\/\/ ── (.+?) ─+$/.exec(l) || /^\/\/ ─+$/.exec(l);
    if (m) sections.push({ line: i + 1, title: m[1] || '(unnamed divider)' });
});
sections.push({ line: lines.length + 1, title: '(EOF)' });
function sectionFor(lineNo) {
    let best = { title: '(before first banner)', line: 0 };
    for (const s of sections) { if (s.line <= lineNo) best = s; else break; }
    return `${best.title}@L${best.line}`;
}

// ── top-level entities: function/class declarations, const/let declarators, and
// top-level IIFEs (an ExpressionStatement whose callee is a function literal) ──
const entities = [];
for (const stmt of ast.body) {
    if (stmt.type === 'FunctionDeclaration' && stmt.id) {
        entities.push({ name: stmt.id.name, kind: 'function', node: stmt, startLine: stmt.loc.start.line, endLine: stmt.loc.end.line });
    } else if (stmt.type === 'ClassDeclaration' && stmt.id) {
        entities.push({ name: stmt.id.name, kind: 'class', node: stmt, startLine: stmt.loc.start.line, endLine: stmt.loc.end.line });
    } else if (stmt.type === 'VariableDeclaration') {
        for (const decl of stmt.declarations) {
            if (decl.id.type !== 'Identifier') continue;
            const init = decl.init;
            const isFn = init && (init.type === 'ArrowFunctionExpression' || init.type === 'FunctionExpression');
            entities.push({
                name: decl.id.name,
                kind: isFn ? 'fn-const' : (stmt.kind === 'const' ? 'const-data' : 'let-state'),
                node: stmt, declNode: decl, startLine: stmt.loc.start.line, endLine: stmt.loc.end.line,
            });
        }
    } else if (stmt.type === 'ExpressionStatement' && stmt.expression.type === 'CallExpression') {
        const callee = stmt.expression.callee;
        if (callee.type === 'ArrowFunctionExpression' || callee.type === 'FunctionExpression') {
            entities.push({ name: `__iife_L${stmt.loc.start.line}`, kind: 'top-iife', node: stmt, startLine: stmt.loc.start.line, endLine: stmt.loc.end.line });
        }
    } else if (stmt.type === 'ImportDeclaration') {
        for (const spec of stmt.specifiers) {
            entities.push({ name: spec.local.name, kind: 'import', node: stmt, startLine: stmt.loc.start.line, endLine: stmt.loc.end.line });
        }
    }
}
for (const e of entities) e.section = sectionFor(e.startLine);

const nameSet = new Set(entities.map(e => e.name));

function collectIdentifiers(node) {
    const ids = new Set();
    walk(node, (n, parent) => {
        if (n.type !== 'Identifier') return;
        if (parent) {
            // Skip the non-reference positions: an object property/method key, a declaration's
            // own name, and a function's own parameter names.
            if (parent.type === 'MemberExpression' && parent.property === n && !parent.computed) return;
            if ((parent.type === 'Property' || parent.type === 'MethodDefinition') && parent.key === n && !parent.computed) return;
            if (parent.type === 'FunctionDeclaration' && parent.id === n) return;
            if ((parent.type === 'FunctionExpression' || parent.type === 'ArrowFunctionExpression') && parent.params.includes(n)) return;
        }
        ids.add(n.name);
    });
    return ids;
}

for (const e of entities) {
    if (e.kind === 'import') { e.deps = []; continue; }
    const scope = e.declNode ? e.declNode.init : e.node;
    const ids = scope ? collectIdentifiers(scope) : new Set();
    e.deps = [...ids].filter(r => nameSet.has(r) && r !== e.name);
}

const inDeg = new Map(entities.map(e => [e.name, 0]));
for (const e of entities) for (const d of e.deps) inDeg.set(d, (inDeg.get(d) || 0) + 1);

if (asJson) {
    const out = entities.filter(e => e.kind !== 'import').map(({ name, kind, startLine, endLine, section, deps }) =>
        ({ name, kind, startLine, endLine, section, deps, inDeg: inDeg.get(name) || 0 }));
    console.log(JSON.stringify({ file: filePath, sections, entities: out }, null, 2));
    process.exit(0);
}

const real = entities.filter(e => e.kind !== 'import');

console.log(`${filePath}: ${real.length} top-level entities across ${sections.length - 1} sections\n`);

if (sectionFilter) {
    const matches = real.filter(e => e.section.toLowerCase().includes(sectionFilter.toLowerCase()));
    if (!matches.length) { console.log(`no section matches "${sectionFilter}"`); process.exit(0); }
    console.log(`=== entities in sections matching "${sectionFilter}" ===`);
    for (const e of matches.sort((a, b) => a.startLine - b.startLine)) {
        console.log(`L${e.startLine}-${e.endLine} [${e.kind}] ${e.name}  size=${e.endLine - e.startLine + 1}  inDeg=${inDeg.get(e.name) || 0}  deps=[${e.deps.join(', ')}]`);
    }
    process.exit(0);
}

console.log('=== top 20 by in-degree (most depended-upon — shared core/state; risky to move alone) ===');
for (const e of real.slice().sort((a, b) => (inDeg.get(b.name) || 0) - (inDeg.get(a.name) || 0)).slice(0, 20)) {
    console.log(`${e.name} [${e.kind}] inDeg=${inDeg.get(e.name)} L${e.startLine} (${e.section})`);
}

console.log('\n=== sections, by first appearance ===');
const bySection = new Map();
for (const e of real) { if (!bySection.has(e.section)) bySection.set(e.section, []); bySection.get(e.section).push(e); }
const secList = [...bySection.entries()].map(([sec, ents]) => ({
    sec, count: ents.length, minL: Math.min(...ents.map(e => e.startLine)), maxL: Math.max(...ents.map(e => e.endLine)), ents,
})).sort((a, b) => a.minL - b.minL);
for (const s of secList) console.log(`${s.sec}  entities=${s.count}  span=${s.maxL - s.minL + 1}L`);

console.log('\n=== cross-section edges (weight desc; high weight = tightly coupled, hard to split apart) ===');
const nameToSection = new Map(real.map(e => [e.name, e.section]));
const edges = new Map();
for (const e of real) for (const d of e.deps) {
    const ds = nameToSection.get(d);
    if (!ds || ds === e.section) continue;
    const key = `${e.section}\t->\t${ds}`;
    edges.set(key, (edges.get(key) || 0) + 1);
}
for (const [k, v] of [...edges.entries()].sort((a, b) => b[1] - a[1]).slice(0, 25)) console.log(`${v}\t${k}`);

console.log('\n(pass --section "<title>" for the full entity list of one section, or --json for machine-readable output)');
