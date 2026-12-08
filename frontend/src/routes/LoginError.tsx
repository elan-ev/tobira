import { Trans, useTranslation } from "react-i18next";
import { graphql } from "react-relay";

import { RootLoader } from "../layout/Root";
import { loadQuery } from "../relay";
import { makeRoute } from "../rauta";
import { LoginErrorQuery } from "./__generated__/LoginErrorQuery.graphql";
import { RealmNav } from "../layout/Navigation";
import { Card } from "@opencast/appkit";
import { useTitle } from "../util";
import { ErrorDetails } from "../util/err";


const PATH = "/~auth/error";

export const LoginErrorRoute = makeRoute({
    url: PATH,
    match: url => {
        if (url.pathname !== PATH) {
            return null;
        }

        const queryRef = loadQuery<LoginErrorQuery>(query, {});
        return {
            render: () => <RootLoader
                {...{ query, queryRef }}
                nav={data => <RealmNav fragRef={data.rootRealm} />}
                render={() => <Page url={url} />}
            />,
            dispose: () => queryRef.dispose(),
        };
    },
});

const query = graphql`
    query LoginErrorQuery {
        ... UserData
        rootRealm { ... NavigationData }
    }
`;

type Props = {
    url: URL;
};

const Page: React.FC<Props> = ({ url }) => {
    const { t } = useTranslation();

    useTitle(t("errors.login-error.title"));

    // Figure out what's wrong
    let message = null;
    let errorDetails = null;

    // The backend always sets `error` to one of its own codes. Parameters sent
    // by the IdP are prefixed with `idp.` and only shown as details.
    const errorCode = url.searchParams.get("error");
    if (errorCode === "access_denied") {
        message = <Trans i18nKey="errors.login-error.access-denied" />;
    } else if (errorCode === "unavailable") {
        message = <Trans i18nKey="errors.login-error.temporarily-unavailable" />;
    } else if (errorCode === "mapping_failed") {
        message = <Trans i18nKey="errors.login-error.mapping-failed" />;
    } else if (errorCode === "unknown_user") {
        message = <Trans i18nKey="errors.login-error.unknown-user" />;
    } else if (errorCode === "enrich_failed") {
        message = <Trans i18nKey="errors.login-error.user-lookup-failed" />;
    } else if (errorCode === "state_missing" || errorCode === "state_mismatch") {
        message = <Trans i18nKey="errors.login-error.invalid-state" />;
    } else if (errorCode === "lti_unknown_platform") {
        message = <Trans i18nKey="errors.login-error.unknown-lms" />;
    } else {
        message = <Trans i18nKey="errors.login-error.internal-error" />;
        errorDetails = "";
        for (const [key, value] of url.searchParams) {
            errorDetails += `${key} = ${value}\n`;
        }
    }

    return (
        <div css={{ display: "flex", flexDirection: "column", alignItems: "center" }}>
            <Card kind="error" iconPos="top" css={{ maxWidth: 700 }}>
                {message}
            </Card>
            {errorDetails && <ErrorDetails
                summary={t("errors.detailed-error-info")}
                body={errorDetails}
            />}
        </div>
    );
};
