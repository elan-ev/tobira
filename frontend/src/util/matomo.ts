import CONFIG from "../config";


declare global {
    interface Window {
        // Set up by the Matomo tracking code in `index.html`, if configured.
        _paq?: unknown[][];
    }
}

/**
 * Query parameters that are removed from URLs reported to Matomo, as they
 * don't change which page is shown and would only fragment the statistics.
 */
const EXCLUDED_QUERY_PARAMS = [
    // Start time of the video
    "t",
];

let lastUrl: string | null = null;

/**
 * Informs Matomo about a navigation, if Matomo is configured. Has to be called
 * after the page has rendered, so that `document.title` is already set.
 *
 * Matomo only reads URL and title once when it's loaded, so we have to set
 * them explicitly on every navigation. This is done even if page view tracking
 * is disabled, so that other events (e.g. from Paella) are attributed to the
 * current page.
 */
export const trackNavigation = (url: URL) => {
    const paq = window._paq;
    if (!paq) {
        return;
    }

    const reportedUrl = new URL(url);
    for (const param of EXCLUDED_QUERY_PARAMS) {
        // Only modify `searchParams` if necessary, as that re-encodes the query.
        if (reportedUrl.searchParams.has(param)) {
            reportedUrl.searchParams.delete(param);
        }
    }

    // The check for duplicates is mainly for `StrictMode`.
    if (reportedUrl.href === lastUrl) {
        return;
    }

    if (lastUrl !== null) {
        paq.push(["setReferrerUrl", lastUrl]);
    }
    paq.push(["setCustomUrl", reportedUrl.href]);
    paq.push(["setDocumentTitle", document.title]);
    if (CONFIG.matomo.trackPageViews) {
        paq.push(["trackPageView"]);
    }
    lastUrl = reportedUrl.href;
};
