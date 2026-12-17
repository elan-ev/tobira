import { execFile } from "node:child_process";
import { createRequire } from "node:module";
import * as path from "node:path";
import { promisify } from "node:util";
import { transformSync, type TransformOptions } from "oxc-transform-relay";
import type { Plugin } from "vite";


/**
 * Relay support:
 * - Runs `relay-compiler`, which generates the artifacts in `__generated__`
 *   folders. Without watchman, the compiler can't work incrementally, so we
 *   always do a full run. That's fast enough and it only writes artifacts
 *   that changed.
 * - Replaces `graphql` tags with imports of these artifacts.
 */
export const relay = (): Plugin => {
    // The transform has to match the compiler's output.
    const { language, eagerEsModules } = createRequire(import.meta.url)("../relay.config.js");
    const transformOptions: TransformOptions = { language, eagerEsModules, sourcemap: true };

    /** Resolves to the compiler's output if it failed, `null` otherwise. */
    const compile = async (root: string): Promise<string | null> => {
        const bin = path.join(root, "node_modules/.bin/relay-compiler");
        try {
            await promisify(execFile)(bin, ["--output", "quiet-with-errors"], { cwd: root });
            return null;
        } catch (e) {
            const { stdout = "", stderr = "" } = e as { stdout?: string; stderr?: string };
            return `${stdout}${stderr}`.trim() || String(e);
        }
    };

    let current: Promise<string | null> | null = null;
    let next: Promise<string | null> | null = null;
    const run = (root: string): Promise<string | null> => {
        if (!current) {
            current = compile(root).finally(() => {
                current = null;
            });
            return current;
        }

        // The current run might have missed the change, so we queue one more
        // run, which is shared by all changes arriving in the meantime.
        next ??= current.then(() => {
            next = null;
            return run(root);
        });
        return next;
    };

    return {
        name: "tobira:relay",
        transform: {
            // Before Vite's own transform, so we get the original TypeScript.
            order: "pre",
            filter: { id: /\.[jt]sx?$/, code: "graphql`" },
            handler(code, id) {
                const { code: out, map, errors } = transformSync(id, code, transformOptions);
                if (errors.length > 0) {
                    this.error(errors.map(e => e.codeframe ?? e.message).join("\n"));
                }
                return { code: out, map };
            },
        },
        // Covers `vite build` and dev server start.
        async buildStart() {
            if (this.environment.name !== "client") {
                return;
            }
            const error = await run(this.environment.config.root);
            if (error && this.environment.mode === "build") {
                this.error(`relay-compiler failed:\n${error}`);
            } else if (error) {
                // Don't stop the dev server, the error might be fixed later.
                this.environment.logger.error(`relay-compiler failed:\n${error}`);
            }
        },
        async hotUpdate({ file, server }) {
            if (this.environment.name !== "client") {
                return;
            }
            const { root, logger } = this.environment.config;
            const relevant = file.startsWith(`${root}/src/`)
                && !file.includes("/__generated__/")
                && /\.(tsx?|graphql)$/.test(file);
            if (!relevant) {
                return;
            }

            const error = await run(root);
            if (error) {
                logger.error(`relay-compiler failed:\n${error}`, { timestamp: true });
                server.ws.send({
                    type: "error",
                    err: { message: error, stack: "", plugin: "tobira:relay" },
                });
                // Otherwise the following update would clear the error overlay.
                return [];
            }
            return undefined;
        },
    };
};
