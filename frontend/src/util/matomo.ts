import CONFIG from "../config";


declare global {
    interface Window {
        // Set up by the Matomo tracking code in `index.html`, if configured.
        _paq?: unknown[][];
    }
}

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
    // The check for duplicates is mainly for `StrictMode`.
    const paq = window._paq;
    if (!paq || url.href === lastUrl) {
        return;
    }

    if (lastUrl !== null) {
        paq.push(["setReferrerUrl", lastUrl]);
    }
    paq.push(["setCustomUrl", url.href]);
    paq.push(["setDocumentTitle", document.title]);
    if (CONFIG.matomo.trackPageViews) {
        paq.push(["trackPageView"]);
    }
    lastUrl = url.href;
};
