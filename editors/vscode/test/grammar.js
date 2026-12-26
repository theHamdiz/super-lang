// Which scopes the TextMate grammar gives the words of a program. `index.js` runs this inside
// VS Code. It also runs alone, with a folder that has `vscode-textmate` and `vscode-oniguruma`,
// such as `resources/app/node_modules` of an installed VS Code:
//
//   node editors/vscode/test/grammar.js FOLDER [FILE.sr …]
//
// Each FILE has to end outside of every text, comment and bracket that the grammar opens.
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");

const GRAMMAR = path.join(__dirname, "../syntaxes/super.tmLanguage.json");

/** A line, and the last scope of some of its words from left to right. */
const LINES = [
  ["Month = i64 where 1 <= it && it <= 12", {
    Month: "entity.name.type.sr", "=": "keyword.operator.sr", i64: "storage.type.sr",
    where: "keyword.control.sr", 12: "constant.numeric.sr", it: "variable.language.sr",
  }],
  ["Odd = i64 /* c */ where it % 2 == 1", {
    Odd: "entity.name.type.sr", c: "comment.block.sr", where: "keyword.control.sr",
  }],
  ['+Name = str where it != ""', {
    "+": "storage.modifier.export.sr", Name: "entity.name.type.sr", where: "keyword.control.sr",
  }],
  ["Late = dates.Month where it > 6", { Month: "entity.name.type.sr", where: "keyword.control.sr" }],
  ["Pause = duration where it > 0.ms", { duration: "storage.type.sr", where: "keyword.control.sr" }],
  ['where = ""', { where: "variable.other.sr" }],
  ["size = i64", { i64: "storage.type.sr" }],
  ["where = size", { where: "variable.other.sr" }],
  ["whole = i64 whereabouts", { whereabouts: "variable.other.sr" }],
  ["find(where: str) : str {", { where: "variable.other.sr", str: "storage.type.sr" }],
  ["    rest = app.where", { where: "variable.other.sr" }],
  ["    a, b = x, where", { where: "variable.other.sr" }],
  ["    if a == where { return where }", { if: "keyword.control.sr", where: "variable.other.sr" }],
  ['    "{where}"', { where: "variable.other.sr" }],
  ['    "{total({a: 1, b: {c: 2}}, last)} text"', {
    total: "variable.other.sr", last: "variable.other.sr", text: "string.quoted.double.sr",
  }],
  ['    "{names.join(\\", \\")} after"', { ",": "string.quoted.double.sr", after: "string.quoted.double.sr" }],
  ['    "{\\"id\\": {id}} end"', { end: "string.quoted.double.sr" }],
  ["}", {}],
  ["User: Loud = extend {", {
    User: "entity.name.type.sr", Loud: "entity.other.inherited-class.sr", extend: "keyword.control.sr",
  }],
  ["    Item: type = i64", { Item: "entity.name.type.sr", type: "support.type.meta.sr", i64: "storage.type.sr" }],
  ["}", {}],
  ["Box[T]: Turn[i64] = extend { turn(self) : i64 => 5 }", {
    Box: "entity.name.type.sr", extend: "keyword.control.sr", turn: "variable.other.sr",
  }],
  ["size = extend", { extend: "variable.other.sr" }],
  ["// Month = i64 where it > 0", { where: "comment.line.double-slash.sr" }],
  ["a, b = f() or 1, g() or 2", { or: "keyword.control.sr" }],
];

async function load(modules) {
  const { loadWASM, OnigScanner, OnigString } = require(path.join(modules, "vscode-oniguruma"));
  const { INITIAL, Registry, parseRawGrammar } = require(path.join(modules, "vscode-textmate"));
  const wasm = fs.readFileSync(path.join(modules, "vscode-oniguruma/release/onig.wasm"));
  await loadWASM(new Uint8Array(wasm).buffer);
  const registry = new Registry({
    onigLib: Promise.resolve({
      createOnigScanner: (sources) => new OnigScanner(sources),
      createOnigString: (text) => new OnigString(text),
    }),
    loadGrammar: async () => parseRawGrammar(fs.readFileSync(GRAMMAR, "utf8"), GRAMMAR),
  });
  return { grammar: await registry.loadGrammar("source.sr"), INITIAL };
}

exports.check = async (modules, files = []) => {
  const { grammar, INITIAL } = await load(modules);
  let state = INITIAL;
  for (const [line, words] of LINES) {
    const { tokens, ruleStack } = grammar.tokenizeLine(line, state);
    state = ruleStack;
    for (const [word, scope] of Object.entries(words)) {
      const at = line.search(new RegExp(/^\w/.test(word) ? `\\b${word}\\b` : `\\${word}`));
      const token = tokens.find((t) => t.startIndex <= at && at < t.endIndex);
      assert.strictEqual(token.scopes.at(-1), scope, `\`${word}\` in \`${line}\``);
    }
  }
  for (const file of files) {
    state = INITIAL;
    for (const line of fs.readFileSync(file, "utf8").split("\n")) {
      state = grammar.tokenizeLine(line, state).ruleStack;
    }
    assert.strictEqual(state.depth, 1, `${file} ends inside of a rule`);
  }
  console.log("ok   words have their scopes");
};

if (require.main === module) {
  const [modules, ...files] = process.argv.slice(2);
  exports.check(path.resolve(modules), files).catch((error) => {
    console.error(`FAILED: ${error.message}`);
    process.exitCode = 1;
  });
}
