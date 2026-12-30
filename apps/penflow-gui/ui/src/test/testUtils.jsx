import { FluentProvider, webLightTheme } from "@fluentui/react-components";
import { render } from "@testing-library/react";
import { translator } from "../lib/i18n.js";

export const tEn = translator("en");

export const mockStyles = new Proxy(
    {},
    {
        get: (_, prop) => String(prop),
    },
);

export function renderWithFluent(ui, options) {
    return render(
        <FluentProvider theme={webLightTheme}>{ui}</FluentProvider>,
        options,
    );
}