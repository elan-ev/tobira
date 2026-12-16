import React, { useRef, useContext, useEffect } from "react";
import { useTranslation } from "react-i18next";
import { graphql, useFragment } from "react-relay";
import { useForm, FormProvider, DefaultValues, useFormContext } from "react-hook-form";
import { FocusTrap } from "focus-trap-react";
import { bug, Button, Card, matchTag, notNullish } from "@opencast/appkit";

import { ConfirmationModal, ConfirmationModalHandle } from "../../../../../../ui/Modal";
import { currentRef } from "../../../../../../util";
import type { EditModeRealmData$key } from "./__generated__/EditModeRealmData.graphql";
import type { EditModeFormRealmData$key } from "./__generated__/EditModeFormRealmData.graphql";
import { EditTitleBlock } from "./Title";
import { EditTextBlock } from "./Text";
import { EditSeriesBlock } from "./Series";
import { EditVideoBlock } from "./Video";
import { EditPlaylistBlock } from "./Playlist";


type EditModeProps = {
    realm: EditModeRealmData$key;
    index: number;
    onCancel?: () => void;
    onSave?: () => void;
    onCompleted?: () => void;
    onError?: (error: Error) => void;
};

type EditModeFormContextContent =
    Omit<EditModeProps, "realm"> & { realm: EditModeFormRealmData$key };

const EditModeFormContext = React.createContext<EditModeFormContextContent | null>(null);

export const EditMode: React.FC<EditModeProps> = props => {
    const { realm: realmRef, index } = props;
    const result = useFragment(graphql`
        fragment EditModeRealmData on Realm {
            blocks {
                ... on TitleBlock { __typename ...TitleEditModeBlockData @alias }
                ... on TextBlock { __typename ...TextEditModeBlockData @alias }
                ... on SeriesBlock { __typename ...SeriesEditModeBlockData @alias }
                ... on VideoBlock { __typename ...VideoEditModeBlockData @alias }
                ... on PlaylistBlock { __typename ...PlaylistEditModeBlockData @alias }
            }
            ...EditModeFormRealmData
        }
    `, realmRef);
    const block = result.blocks[index];

    return <EditModeFormContext.Provider value={{ ...props, realm: result }}>
        {matchTag(block, "__typename", {
            "TitleBlock": b => <EditTitleBlock block={notNullish(b.TitleEditModeBlockData)} />,
            "TextBlock": b => <EditTextBlock block={notNullish(b.TextEditModeBlockData)} />,
            "SeriesBlock": b => <EditSeriesBlock block={notNullish(b.SeriesEditModeBlockData)} />,
            "VideoBlock": b => <EditVideoBlock block={notNullish(b.VideoEditModeBlockData)} />,
            "PlaylistBlock": b => (
                <EditPlaylistBlock block={notNullish(b.PlaylistEditModeBlockData)} />
            ),
            "%other": () => bug("unknown block type"),
        })}
    </EditModeFormContext.Provider>;
};


type EditModeFormProps<FormData, ApiData = FormData> = {
    save: (config: {
        variables: {
            id: string;
            set: ApiData;
        };
        onCompleted?: () => void;
        onError?: (error: Error) => void;
    }) => void;
    create: (config: {
        variables: {
            realm: string;
            index: number;
            block: ApiData;
        };
        onCompleted?: () => void;
        onError?: (error: Error) => void;
    }) => void;
    map: (data: FormData) => ApiData;
    defaultValues?: DefaultValues<FormData>;
};

export const EditModeForm = <FormData extends object, ApiData extends object>({
    save, create, children, map, defaultValues,
}: React.PropsWithChildren<EditModeFormProps<FormData, ApiData>>) => {
    const { realm: realmRef, index, onSave, onCancel, onCompleted, onError }
        = useContext(EditModeFormContext) ?? bug("missing context provider");

    const { t } = useTranslation();
    const modalRef = useRef<ConfirmationModalHandle>(null);
    const ref = useRef<HTMLFormElement>(null);
    const form = useForm<FormData>({ defaultValues });
    const isDirty = form.formState.isDirty;


    const handleOnCancel = () => {
        if (isDirty) {
            currentRef(modalRef).open();
        } else {
            onCancel?.();
        }
    };

    const handleEsc = (ev: KeyboardEvent) => {
        // Pressing Escape cancels the edit mode.
        if (ev.key === "Escape" || ev.key === "Esc") {
            ev.stopPropagation();
            handleOnCancel();
        }
    };

    useEffect(() => {
        document.addEventListener("keydown", handleEsc);
        return () => document.removeEventListener("keydown", handleEsc);
    }, [isDirty]);

    const { id: realm, blocks } = useFragment(graphql`
        fragment EditModeFormRealmData on Realm {
            id
            blocks { id }
        }
    `, realmRef);
    const { id } = blocks[index];


    const onSubmit = form.handleSubmit(data => {
        onSave?.();

        if (id.startsWith("cl")) {
            create({
                variables: {
                    realm,
                    index,
                    block: map(data),
                },
                onCompleted,
                onError,
            });
        } else {
            save({
                variables: {
                    id,
                    set: map(data),
                },
                onCompleted,
                onError,
            });
        }
    });


    return <FormProvider {...form}>
        <FocusTrap focusTrapOptions={{ clickOutsideDeactivates: true }}>
            <form {...{ ref, onSubmit }}>
                {children}
                <EditModeButtons onCancel={handleOnCancel} />
            </form>
        </FocusTrap>
        <ConfirmationModal
            title={t("manage.block.confirm-cancel")}
            buttonContent={t("manage.block.cancel")}
            onSubmit={onCancel}
            ref={modalRef}
        >
            <p>{t("manage.block.cancel-warning")}</p>
        </ConfirmationModal>
    </FormProvider>;
};


type EditModeButtonsProps = {
    onCancel: () => void;
};

const EditModeButtons: React.FC<EditModeButtonsProps> = ({ onCancel }) => {
    const { t } = useTranslation();

    return <div css={{
        marginTop: 12,
        display: "flex",
        justifyContent: "flex-end",
        gap: 12,
    }}>
        <Button
            kind="danger"
            onClick={onCancel}
        >
            {t("manage.block.cancel")}
        </Button>
        <Button kind="call-to-action" type="submit">
            {t("general.action.save")}
        </Button>
    </div>;
};


type EditModeErrorProps = {
    blockType: "event" | "playlist" | "series";
}

export const EditModeError: React.FC<EditModeErrorProps> = ({ blockType }) => {
    const { t } = useTranslation();
    const { formState: { errors } } = useFormContext();

    return blockType in errors && (
        <div css={{ margin: "8px 0" }}>
            <Card kind="error">
                {t(`manage.block.${blockType}.invalid`)}
            </Card>
        </div>
    );
};
