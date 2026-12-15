import { execFile } from "node:child_process";
import * as path from "node:path";
import { promisify } from "node:util";
import type { Plugin } from "vite";


/**
 * Runs `relay-compiler`, which generates the artifacts in `__generated__`
 * folders. (`vite-plugin-relay` only transforms `graphql` tags.)
 *
 * Without watchman, the compiler can't work incrementally, so we always do a
 * full run. That's fast enough and it only writes artifacts that changed.
 */
export const relayCompiler = (): Plugin => {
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
        name: "tobira:relay-compiler",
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
                    err: { message: error, stack: "", plugin: "tobira:relay-compiler" },
                });
                // Otherwise the following update would clear the error overlay.
                return [];
            }
            return undefined;
        },
    };
};
