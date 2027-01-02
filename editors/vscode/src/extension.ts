import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as vscode from "vscode";
import {
  LanguageClient,
  LanguageClientOptions,
  ServerOptions,
  Trace,
} from "vscode-languageclient/node";

const LANGUAGE_ID = "super";
const CLIENT_ID = "super-lsp";
const CLIENT_NAME = "Super Language Server";
const TASK_TYPE = "super";

/** What the tasks and commands run, with the arguments before the file. */
const SUBCOMMANDS: Record<string, string[]> = {
  run: ["run"],
  check: ["check"],
  lint: ["lint"],
  fmt: ["fmt"],
  verify: ["verify"],
  build: ["build", "--release"],
  test: ["test"],
};

let client: LanguageClient | undefined;

function isFile(candidate: string): boolean {
  try {
    return fs.statSync(candidate).isFile();
  } catch {
    return false;
  }
}

/** The folders where the installer (`install.sh`, `install.ps1`) and cargo put `super`. */
function installFolders(): string[] {
  const folders: string[] = [];
  if (process.env.SUPER_HOME) {
    folders.push(path.join(process.env.SUPER_HOME, "bin"));
  }
  folders.push(path.join(os.homedir(), ".super", "bin"));
  if (process.env.XDG_DATA_HOME) {
    folders.push(path.join(process.env.XDG_DATA_HOME, "super", "bin"));
  }
  const cargo = process.env.CARGO_HOME ?? path.join(os.homedir(), ".cargo");
  folders.push(path.join(cargo, "bin"));
  return folders;
}

/** The `super` program. It finds its standard library itself. */
function findSuper(): string | undefined {
  const configured = vscode.workspace
    .getConfiguration("super")
    .get<string>("languageServerPath")
    ?.trim();
  if (configured) {
    return configured;
  }
  const name = process.platform === "win32" ? "super.exe" : "super";
  const onPath = (process.env.PATH ?? "").split(path.delimiter).filter(Boolean);
  const built = (vscode.workspace.workspaceFolders ?? []).flatMap((folder) =>
    ["release", "debug"].map((profile) =>
      path.join(folder.uri.fsPath, "target", profile)
    )
  );
  return [...onPath, ...installFolders(), ...built]
    .map((folder) => path.join(folder, name))
    .find(isFile);
}

async function startLanguageClient(): Promise<void> {
  const command = findSuper();
  if (!command) {
    void vscode.window.showWarningMessage(
      "Super: `super` was not found. Install it, or set `super.languageServerPath`."
    );
    return;
  }
  const settings = vscode.workspace.getConfiguration("super");
  const args = settings.get<string[]>("languageServerArgs") ?? ["lsp"];
  const serverOptions: ServerOptions = { command, args };
  const clientOptions: LanguageClientOptions = {
    documentSelector: [{ scheme: "file", language: LANGUAGE_ID }],
    outputChannelName: CLIENT_NAME,
  };
  client = new LanguageClient(CLIENT_ID, CLIENT_NAME, serverOptions, clientOptions);
  const trace = settings.get<string>("trace.server") ?? "off";
  await client.setTrace(Trace.fromString(trace));
  await client.start();
}

async function stopLanguageClient(): Promise<void> {
  const running = client;
  client = undefined;
  await running?.stop();
}

function superTask(
  sub: string,
  file: string | undefined,
  definition: vscode.TaskDefinition
): vscode.Task {
  const args = [...SUBCOMMANDS[sub]];
  if (file) {
    args.push(file);
  }
  const folder = file
    ? vscode.workspace.getWorkspaceFolder(vscode.Uri.file(file))
    : vscode.workspace.workspaceFolders?.[0];
  const task = new vscode.Task(
    definition,
    folder ?? vscode.TaskScope.Workspace,
    file ? `${sub} ${path.basename(file)}` : sub,
    TASK_TYPE,
    new vscode.ProcessExecution(findSuper() ?? "super", args, {
      cwd: folder?.uri.fsPath ?? (file ? path.dirname(file) : undefined),
    }),
    sub === "run" ? [] : ["$super", "$super-lint"]
  );
  if (sub === "build") {
    task.group = vscode.TaskGroup.Build;
  } else if (sub === "test") {
    task.group = vscode.TaskGroup.Test;
  }
  return task;
}

/** Tasks without a file work on the pod of the workspace. */
class SuperTaskProvider implements vscode.TaskProvider {
  provideTasks(): vscode.Task[] {
    return Object.keys(SUBCOMMANDS).map((sub) =>
      superTask(sub, undefined, { type: TASK_TYPE, task: sub })
    );
  }

  resolveTask(task: vscode.Task): vscode.Task | undefined {
    const { task: sub, file } = task.definition;
    if (typeof sub !== "string" || !(sub in SUBCOMMANDS)) {
      return undefined;
    }
    return superTask(sub, file, task.definition);
  }
}

async function runOnFile(sub: string, uri?: string): Promise<void> {
  const document = uri
    ? await vscode.workspace.openTextDocument(vscode.Uri.parse(uri, true))
    : vscode.window.activeTextEditor?.document;
  if (document?.languageId !== LANGUAGE_ID) {
    void vscode.window.showErrorMessage("Super: open a .sr file first.");
    return;
  }
  if (document.isDirty) {
    await document.save();
  }
  const file = document.uri.fsPath;
  const definition = { type: TASK_TYPE, task: sub, file };
  await vscode.tasks.executeTask(superTask(sub, file, definition));
}

export async function activate(context: vscode.ExtensionContext): Promise<void> {
  const command = (id: string, run: (...args: string[]) => Promise<void>) =>
    vscode.commands.registerCommand(id, run);
  context.subscriptions.push(
    vscode.tasks.registerTaskProvider(TASK_TYPE, new SuperTaskProvider()),
    command("super.runCurrentFile", () => runOnFile("run")),
    command("super.checkCurrentFile", () => runOnFile("check")),
    command("super.testCurrentFile", () => runOnFile("test")),
    command("super.lintCurrentFile", () => runOnFile("lint")),
    // The language server offers this one above each law.
    command("super.verifyLaw", (uri) => runOnFile("verify", uri)),
    command("super.restartServer", async () => {
      await stopLanguageClient();
      await startLanguageClient();
    })
  );
  await startLanguageClient();
}

export async function deactivate(): Promise<void> {
  await stopLanguageClient();
}
