// Runs inside a real VS Code and checks what the extension shows there:
//
//   npm run compile
//   code --extensionDevelopmentPath="$PWD" --extensionTestsPath="$PWD/test" FOLDER
//
// `super` has to be where the extension looks for it. FOLDER is a scratch folder.
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");
const vscode = require("vscode");
const grammar = require("./grammar.js");

const SOURCE = `/// Twice the number.
twice(n: i64) : i64 => n * 2

main() {
    size = twice(21)
    print("{size}")
}

#law("twice is adding")
twice_adds(n: i64) { #assert(twice(n) == n + n) }

test "twice" { assert_eq(twice(2), 4) }
`;

/** Ask until the answer is good; the server works in the background. */
async function eventually(what, ask, good) {
  let answer;
  for (const end = Date.now() + 30_000; Date.now() < end; ) {
    answer = await ask();
    if (good(answer)) {
      console.log(`ok   ${what}`);
      return answer;
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  assert.fail(`${what}, found ${JSON.stringify(answer)}`);
}

/** The exit status of the task that `start` runs. */
function taskEnd(start) {
  return new Promise((resolve, reject) => {
    const late = setTimeout(() => reject(new Error("the task did not end")), 60_000);
    const ended = vscode.tasks.onDidEndTaskProcess((event) => {
      ended.dispose();
      clearTimeout(late);
      resolve(event.exitCode);
    });
    start().catch(reject);
  });
}

async function change(document, line, text) {
  const edit = new vscode.WorkspaceEdit();
  edit.replace(document.uri, document.lineAt(line).range, text);
  assert(await vscode.workspace.applyEdit(edit));
}

/** The TextMate engine of this VS Code; its place differs between versions. */
async function scopes() {
  const folders = ["node_modules", "node_modules.asar"].map((name) => path.join(vscode.env.appRoot, name));
  const engine = folders.find((folder) => fs.existsSync(path.join(folder, "vscode-textmate/package.json")));
  if (engine) await grammar.check(engine);
  else console.log("skip the scopes: no TextMate engine in this VS Code");
}

exports.run = async () => {
  await scopes();
  const folder = vscode.workspace.workspaceFolders[0].uri.fsPath;
  fs.writeFileSync(path.join(folder, "Pod.toml"), '[pod]\nname = "editor"\nversion = "0.1.0"\n');
  const file = path.join(folder, "main.sr");
  fs.writeFileSync(file, SOURCE);

  const document = await vscode.workspace.openTextDocument(file);
  await vscode.window.showTextDocument(document);
  assert.strictEqual(document.languageId, "super");
  const { uri } = document;
  const call = new vscode.Position(4, 13);
  const ask = (command, ...args) => () => vscode.commands.executeCommand(command, uri, ...args);

  await eventually(
    "hover shows the declaration and its comment",
    ask("vscode.executeHoverProvider", call),
    (hovers) => {
      const text = JSON.stringify((hovers ?? []).flatMap((h) => h.contents.map((c) => c.value ?? c)));
      return text.includes("twice(n: i64)") && text.includes("Twice the number");
    }
  );
  await eventually(
    "definition finds the function",
    ask("vscode.executeDefinitionProvider", call),
    (places) => (places?.[0]?.range ?? places?.[0]?.targetRange)?.start.line === 1
  );
  await eventually(
    "completion offers the variable",
    ask("vscode.executeCompletionItemProvider", new vscode.Position(5, 12)),
    (list) => list?.items.some((item) => (item.label.label ?? item.label) === "size")
  );
  await eventually(
    "the outline lists the functions",
    ask("vscode.executeDocumentSymbolProvider"),
    (symbols) => ["twice", "main"].every((name) => symbols?.some((s) => s.name.includes(name)))
  );
  await eventually(
    "a law has its button",
    ask("vscode.executeCodeLensProvider", 10),
    (lenses) => lenses?.some((lens) => lens.command?.command === "super.verifyLaw")
  );
  await eventually(
    "words have their colours",
    ask("vscode.provideDocumentSemanticTokens"),
    (tokens) => tokens?.data.length > 0
  );

  const rename = await vscode.commands.executeCommand(
    "vscode.executeDocumentRenameProvider", uri, new vscode.Position(4, 5), "total"
  );
  assert(await vscode.workspace.applyEdit(rename));
  assert(document.getText().includes('print("{total}")'), document.getText());
  console.log("ok   rename reaches the hole of a text");

  const errors = () =>
    vscode.languages.getDiagnostics(uri).filter((d) => d.severity === vscode.DiagnosticSeverity.Error);
  await change(document, 4, '    total = twice("no")');
  const [mark] = await eventually("a mistake is marked", async () => errors(), (all) => all.length > 0);
  assert.strictEqual(mark.range.start.line, 4);
  assert.strictEqual(String(mark.code?.value ?? mark.code), "E0201");
  await change(document, 4, "  total = twice(21)");
  await eventually("the mark goes away with the mistake", async () => errors(), (all) => all.length === 0);

  const edits = await vscode.commands.executeCommand(
    "vscode.executeFormatDocumentProvider", uri, { tabSize: 4, insertSpaces: true }
  );
  const format = new vscode.WorkspaceEdit();
  format.set(uri, edits);
  assert(await vscode.workspace.applyEdit(format));
  assert.strictEqual(document.lineAt(4).text, "    total = twice(21)");
  console.log("ok   format gives the line its place");

  for (const [command, ...args] of [
    ["super.runCurrentFile"],
    ["super.checkCurrentFile"],
    ["super.testCurrentFile"],
    ["super.lintCurrentFile"],
    ["super.verifyLaw", uri.toString()],
  ]) {
    const status = await taskEnd(() => vscode.commands.executeCommand(command, ...args));
    assert.strictEqual(status, 0, command);
    console.log(`ok   ${command}`);
  }
  const tasks = await vscode.tasks.fetchTasks({ type: "super" });
  assert(tasks.some((task) => task.name === "build"), "tasks of the workspace");
  console.log("ok   the workspace has tasks");

  await vscode.commands.executeCommand("super.restartServer");
  await eventually(
    "the server answers after a restart",
    ask("vscode.executeHoverProvider", call),
    (hovers) => hovers?.length > 0
  );
};
