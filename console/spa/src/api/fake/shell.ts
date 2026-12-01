import type { Placed } from "../types/cluster";
import { base, children, decode, normal, walk, type Tree } from "./tree";

export type Screen = { write: (text: string) => void; exit: (code: number) => void };

const started = Date.now() - 3 * 86400_000 - 4 * 3600_000;

function uptime(): string {
  const minutes = Math.floor((Date.now() - started) / 60000);
  const days = Math.floor(minutes / 1440);
  const hours = Math.floor((minutes % 1440) / 60);
  const clock = new Date().toISOString().slice(11, 19);
  return ` ${clock} up ${days} days, ${String(hours).padStart(2, " ")}:${String(minutes % 60).padStart(2, "0")},  1 user,  load average: 0.${Math.floor(Math.random() * 90 + 10)}, 0.31, 0.27`;
}

function permissions(type: string, mode: number): string {
  const letter = type === "directory" ? "d" : type === "symlink" ? "l" : type === "other" ? "c" : "-";
  const bits = ["r", "w", "x"];
  let out = letter;
  for (let shift = 8; shift >= 0; shift--) out += mode & (1 << shift) ? bits[(8 - shift) % 3] : "-";
  return out;
}

export function run(line: string, machine: Placed, tree: Tree, user: string, cwd: { at: string }): { out: string; code: number } {
  const words = line.trim().split(/\s+/).filter((word) => word !== "");
  const [command, ...args] = words;
  const hostname = machine.name ?? machine.id;
  const crlf = (text: string): string => text.replace(/\r?\n/g, "\r\n");
  switch (command) {
    case undefined:
      return { out: "", code: 0 };
    case "uname":
      return { out: args.includes("-a") ? `Linux ${hostname} 6.18.0-virtax #1 SMP PREEMPT_DYNAMIC x86_64 GNU/Linux\r\n` : "Linux\r\n", code: 0 };
    case "uptime":
      return { out: `${uptime()}\r\n`, code: 0 };
    case "hostname":
      return { out: `${hostname}\r\n`, code: 0 };
    case "whoami":
      return { out: `${user}\r\n`, code: 0 };
    case "id":
      return { out: user === "root" ? "uid=0(root) gid=0(root) groups=0(root)\r\n" : `uid=1000(${user}) gid=1000(${user}) groups=1000(${user})\r\n`, code: 0 };
    case "pwd":
      return { out: `${cwd.at}\r\n`, code: 0 };
    case "date":
      return { out: `${new Date().toUTCString()}\r\n`, code: 0 };
    case "echo":
      return { out: `${args.join(" ")}\r\n`, code: 0 };
    case "nproc":
      return { out: `${machine.shape.cpus}\r\n`, code: 0 };
    case "free": {
      const total = Math.floor(machine.shape.memory / 1048576);
      const used = Math.floor(total * 0.41);
      return {
        out: `               total        used        free      shared  buff/cache   available\r\nMem:      ${String(total).padStart(10)}  ${String(used).padStart(10)}  ${String(total - used - 300).padStart(10)}          12         300  ${String(total - used).padStart(10)}\r\nSwap:              0           0           0\r\n`,
        code: 0,
      };
    }
    case "df":
      return { out: "Filesystem      Size  Used Avail Use% Mounted on\r\n/dev/vda         20G  6.1G   13G  32% /\r\nvirtax          128M   41M   87M  33% /virtax\r\ntmpfs           2.0G     0  2.0G   0% /tmp\r\n", code: 0 };
    case "ps":
      return {
        out: "    PID TTY          TIME CMD\r\n      1 ?        00:00:03 " + (machine.inside?.command?.[0] ?? "init") + "\r\n     42 pts/0    00:00:00 bash\r\n     97 pts/0    00:00:00 ps\r\n",
        code: 0,
      };
    case "cd": {
      const target = normal(args[0] ?? tree.home, cwd.at);
      const found = walk(tree, target, true);
      if ("trouble" in found || !found.node) return { out: `bash: cd: ${args[0]}: No such file or directory\r\n`, code: 1 };
      if (found.node.type !== "directory") return { out: `bash: cd: ${args[0]}: Not a directory\r\n`, code: 1 };
      cwd.at = found.path;
      return { out: "", code: 0 };
    }
    case "ls":
    case "ll": {
      const long = command === "ll" || args.some((arg) => arg.startsWith("-") && arg.includes("l"));
      const all = command === "ll" || args.some((arg) => arg.startsWith("-") && arg.includes("a"));
      const target = normal(args.find((arg) => !arg.startsWith("-")) ?? ".", cwd.at);
      const found = walk(tree, target, true);
      if ("trouble" in found || !found.node) return { out: `ls: cannot access '${args.find((arg) => !arg.startsWith("-")) ?? target}': No such file or directory\r\n`, code: 2 };
      const paths = found.node.type === "directory" ? children(tree, found.path) : [found.path];
      const shown = paths.filter((path) => all || !base(path).startsWith("."));
      if (!long) return { out: shown.length ? `${shown.map(base).join("  ")}\r\n` : "", code: 0 };
      const lines = shown.map((path) => {
        const node = tree.nodes.get(path)!;
        const size = node.type === "file" ? node.bytes.length : node.type === "directory" ? 4096 : node.type === "symlink" ? node.to.length : 0;
        const when = new Date(node.modified).toUTCString().slice(5, 22);
        const owner = node.uid === 0 ? "root" : node.uid === 999 ? "postgres" : user;
        return `${permissions(node.type, node.mode)} 1 ${owner.padEnd(8)} ${owner.padEnd(8)} ${String(size).padStart(7)} ${when} ${base(path)}${node.type === "symlink" ? ` -> ${node.to}` : ""}`;
      });
      return { out: `total ${shown.length * 4}\r\n${lines.join("\r\n")}\r\n`, code: 0 };
    }
    case "cat": {
      let out = "";
      let code = 0;
      for (const arg of args) {
        const found = walk(tree, normal(arg, cwd.at), true);
        if ("trouble" in found || !found.node) {
          out += `cat: ${arg}: No such file or directory\r\n`;
          code = 1;
        } else if (found.node.type === "directory") {
          out += `cat: ${arg}: Is a directory\r\n`;
          code = 1;
        } else if (found.node.type === "file") {
          out += crlf(decode(found.node.bytes.slice(0, 8192)));
        }
      }
      return { out, code };
    }
    case "env": {
      const env = { PATH: "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin", HOSTNAME: hostname, HOME: tree.home, ...Object.fromEntries(Object.entries(machine.inside?.env ?? {}).map(([key, value]) => [key, typeof value === "string" ? value : "********"])) };
      return { out: Object.entries(env).map(([key, value]) => `${key}=${value}`).join("\r\n") + "\r\n", code: 0 };
    }
    case "clear":
      return { out: "\u001b[H\u001b[2J", code: 0 };
    case "help":
      return { out: "commands: ls, cd, pwd, cat, echo, env, uname -a, uptime, hostname, whoami, id, date, free, df, ps, nproc, clear, exit\r\n", code: 0 };
    case "true":
      return { out: "", code: 0 };
    case "false":
      return { out: "", code: 1 };
    default:
      return { out: `bash: ${command}: command not found\r\n`, code: 127 };
  }
}

export function shell(machine: Placed, tree: Tree, user: string, screen: Screen, cwd?: string): { type: (text: string) => void; interrupt: () => void } {
  const place = { at: cwd ? normal(cwd, tree.home) : tree.home };
  const hostname = machine.name ?? machine.id;
  const prompt = (): void => {
    const where = place.at === tree.home ? "~" : place.at.startsWith(`${tree.home}/`) ? `~${place.at.slice(tree.home.length)}` : place.at;
    screen.write(`\u001b[1;32m${user}@${hostname}\u001b[0m:\u001b[1;34m${where}\u001b[0m${user === "root" ? "#" : "$"} `);
  };
  let line = "";
  let escape = "";
  let done = false;
  prompt();
  return {
    interrupt: () => {
      if (done) return;
      line = "";
      screen.write("^C\r\n");
      prompt();
    },
    type: (text) => {
      for (const char of text) {
        if (done) return;
        if (escape !== "") {
          escape += char;
          if (/[A-Za-z~]/.test(char) && escape.length > 1) escape = "";
          continue;
        }
        if (char === "\u001b") {
          escape = char;
          continue;
        }
        if (char === "\r" || char === "\n") {
          screen.write("\r\n");
          const said = line.trim();
          line = "";
          if (said === "exit" || said === "logout") {
            done = true;
            screen.write("logout\r\n");
            screen.exit(0);
            return;
          }
          const { out } = run(said, machine, tree, user, place);
          screen.write(out);
          prompt();
        } else if (char === "\u007f" || char === "\b") {
          if (line.length > 0) {
            line = line.slice(0, -1);
            screen.write("\b \b");
          }
        } else if (char === "\u0003") {
          line = "";
          screen.write("^C\r\n");
          prompt();
        } else if (char === "\u0004") {
          if (line === "") {
            done = true;
            screen.write("logout\r\n");
            screen.exit(0);
            return;
          }
        } else if (char === "\u000c") {
          screen.write("\u001b[H\u001b[2J");
          prompt();
          screen.write(line);
        } else if (char >= " ") {
          line += char;
          screen.write(char);
        }
      }
    },
  };
}
