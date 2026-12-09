// Minimisation is the primary defence against credentials in the diagnostic log: a log call must not
// interpolate a value whose name says it is a secret. Log the length (or a boolean) instead. The Go side
// has the same rule in engine/cmd/nosecretlog_test.go.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import * as espree from 'espree';

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
const SECRET_NAME = /token|passw(or)?d|cookie|authorization|secret|api_?key|bearer|credential/i;
const CONSOLE_METHODS = new Set(['log', 'info', 'warn', 'error', 'debug']);

function isLogCall(node) {
    const c = node.callee;
    if (c.type !== 'MemberExpression' || c.computed || c.property.type !== 'Identifier') return false;
    if (c.object.type === 'Identifier' && c.object.name === 'console') return CONSOLE_METHODS.has(c.property.name);
    // logger.log(level, channel, message) and friends
    return c.object.type === 'Identifier' && /^(logger|log|lg)$/.test(c.object.name) && ['log', 'fatal'].includes(c.property.name);
}

// Names of secret-looking values a node interpolates. A length, a typeof, a negation or Boolean() is a
// property of the secret, not the secret.
function secretRefs(node, out = []) {
    if (!node || typeof node.type !== 'string') return out;
    switch (node.type) {
        case 'Identifier':
            if (SECRET_NAME.test(node.name)) out.push(node.name);
            return out;
        case 'MemberExpression': {
            const prop = !node.computed && node.property.type === 'Identifier' ? node.property.name : null;
            if (prop === 'length' || prop === 'byteLength' || prop === 'size') return out;
            secretRefs(node.object, out);
            if (prop && SECRET_NAME.test(prop)) out.push(prop);
            else if (node.computed) secretRefs(node.property, out);
            return out;
        }
        case 'UnaryExpression':
            if (['typeof', '!', 'void'].includes(node.operator)) return out;
            return secretRefs(node.argument, out);
        case 'CallExpression':
            if (node.callee.type === 'Identifier' && node.callee.name === 'Boolean') return out;
            secretRefs(node.callee, out);
            node.arguments.forEach((a) => secretRefs(a, out));
            return out;
        case 'Property':
            if (node.computed) secretRefs(node.key, out);
            return secretRefs(node.value, out);
        case 'Literal':
        case 'TemplateElement':
            return out;
        default:
            for (const [k, v] of Object.entries(node)) {
                if (k === 'type' || k === 'loc' || k === 'start' || k === 'end' || k === 'range') continue;
                if (Array.isArray(v)) v.forEach((x) => x && typeof x.type === 'string' && secretRefs(x, out));
                else if (v && typeof v.type === 'string') secretRefs(v, out);
            }
            return out;
    }
}

function findViolations(source, file = 'x.js') {
    const ast = espree.parse(source, { ecmaVersion: 'latest', sourceType: 'module', loc: true });
    const found = [];
    (function walk(node) {
        if (!node || typeof node.type !== 'string') return;
        if (node.type === 'CallExpression' && isLogCall(node)) {
            for (const arg of node.arguments) for (const name of secretRefs(arg)) found.push(`${file}:${node.loc.start.line} logs "${name}"`);
        }
        for (const [k, v] of Object.entries(node)) {
            if (k === 'loc') continue;
            if (Array.isArray(v)) v.forEach(walk);
            else if (v && typeof v.type === 'string') walk(v);
        }
    })(ast);
    return found;
}

test('the scanner flags interpolated secrets and accepts lengths', () => {
    assert.equal(findViolations('console.log("t", token)').length, 1);
    assert.equal(findViolations('console.error(`bad ${cfg.mediaUserToken}`)').length, 1);
    assert.equal(findViolations('console.warn("x", { cookie })').length, 1);
    assert.equal(findViolations('logger.log("info", "main", authorization)').length, 1);
    assert.equal(findViolations('console.log("token len", token.length, typeof token, !!token, Boolean(token))').length, 0);
    assert.equal(findViolations('console.log("token present", { tokenLen: t.length })').length, 0);
    assert.equal(findViolations('console.log("no secrets here", name)').length, 0);
});

test('no log call in the app interpolates a secret-named value', () => {
    const files = [];
    for (const f of fs.readdirSync(root)) if (/\.(mjs|cjs)$/.test(f)) files.push(path.join(root, f));
    const eng = path.join(root, 'src', 'engine');
    for (const f of fs.readdirSync(eng)) if (f.endsWith('.js')) files.push(path.join(eng, f));
    const violations = [];
    for (const file of files) {
        const src = fs.readFileSync(file, 'utf8');
        try { violations.push(...findViolations(src, path.relative(root, file))); } catch (e) { violations.push(`${path.relative(root, file)}: unparsable (${e.message})`); }
    }
    assert.deepEqual(violations, [], 'log the length or a boolean instead:\n' + violations.join('\n'));
});
