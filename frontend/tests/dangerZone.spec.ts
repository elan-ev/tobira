import { expect } from "@playwright/test";
import { test } from "./util/data";
import { USERS, login } from "./util/user";
import { realmTypes } from "./util/realm";

for (const realmType of realmTypes) {
    test(`${realmType} danger zone`, async ({
        page, browserName, standardData, activeSearchIndex,
    }) => {
        test.skip(browserName === "webkit", "Skip safari because it doesn't allow http logins");

        const userid = realmType === "User realm" ? "morgan" : "sabine";
        const parentPageName = realmType === "User realm" ? USERS[userid] : "Far side";
        await test.step("Setup", async () => {
            await page.goto("/");
            await login(page, userid);

            // Go to a non-root realm
            if (realmType === "Regular realm") {
                await page.locator("nav").getByRole("link", { name: parentPageName }).click();
                await expect(page).toHaveURL("/moon");
            }

            // Go to user realm
            if (realmType === "User realm") {
                await page.goto(`/@${userid}`);
                await expect(page).toHaveURL(`/@${userid}`);
            }

            // Wait for new page to be loaded
            await expect(page.getByRole("heading", { level: 1, name: parentPageName, exact: true }))
                .toBeVisible();

            await page.getByRole("link", { name: "Page settings" }).click();
        });

        if (realmType === "Regular realm") {
            await test.step("Path changing", async () => {
                await test.step("Path can be changed", async () => {
                    const pathInput = page.locator("input[name='pathSegment']");
                    await pathInput.fill("new-path");
                    await page.getByRole("button", { name: "Change path segment" }).click();

                    await expect(page).toHaveURL("~manage/realm?path=%2Fnew-path");
                });

                await test.step("Links are updated", async () => {
                    const testLink = async (linkName: string, heading: string) => {
                        await page.getByRole("link", { name: linkName }).first().click();
                        await expect(page.getByRole("heading", { name: heading, exact: true }))
                            .toBeVisible();
                    };

                    await testLink("Go to page", "Far side");
                    await testLink("Page settings", "Settings of page “Far side”");
                    await testLink("Edit page content", "Edit page “Far side”");
                    await testLink("Add subpage", "Add page");
                    await testLink("Finanzamt", "Finanzamt");
                    await testLink("Far side", "Far side");
                });
            });
        }


        await test.step("Page can be deleted", async () => {
            const deleteButton = page.getByRole("main").getByRole("button", { name: "Delete" });
            // The confirmation modal has no dialog role, so we find it by its "Cancel" button.
            const confirmButton = page.locator("form")
                .filter({ has: page.getByRole("button", { name: "Cancel" }) })
                .getByRole("button", { name: "Delete" });

            if (realmType === "User realm") {
                await deleteButton.click();
                await confirmButton.click();

                await expect(page.getByRole("heading", { name: "Tobira Videoportal" }))
                    .toBeVisible();

                await page.goto(`/@${userid}`);
                await expect(page.getByRole("button", { name: "Create your own page" }))
                    .toBeVisible();
            } else {
                await page.getByRole("link", { name: "Page settings" }).click();

                await deleteButton.click();
                await confirmButton.click();

                await expect(page.getByRole("heading", { name: "Tobira Videoportal" }))
                    .toBeVisible();

                await expect(page.getByRole("link", { name: "Far side" }))
                    .toBeHidden();
            }
        });
    });
}

