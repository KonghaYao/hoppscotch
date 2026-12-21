import { Text, View } from "nsh";
import { Icon } from "./Icon";
import { Button, Tooltip } from "nsh/base";

interface Props {
  graphql: boolean;
  model: {
    pending?: boolean;
    connected?: boolean;
    primary: string;
    alternate: string;
    kind?: "query";
    operation?: string;
    save?: string;
    modifier?: string;
    icons?: { run: string; stop: string; save: string };
  };
  theme: {
    primaryLight: string;
    secondary: string;
    accent: string;
    accentDark: string;
    accentContrast: string;
  };
  act: (value: string) => void;
}

// The host keeps the operation AST, headers, request bodies and credentials.
// Only the visible labels, action availability and progress enter the player.
export function Request(p: Props) {
  const busy = () => p.graphql && !!p.model.pending;
  const alternate = () => p.graphql ? p.model.connected : p.model.pending;
  const label = () => alternate() ? p.model.alternate : p.model.primary;

  function press() {
    if (busy()) return;
    if (p.graphql) p.act(p.model.connected ? "disconnect" : "connect");
    else p.act(p.model.pending ? "cancel" : "send");
  }

  return (
    <If when={p.model.kind === "query"} else={
      <Button
        onPress={press}
        accessibilityLabel={label()}
        disabled={busy()}
        busy={busy()}
        class="cursor-pointer active:opacity-90"
        style={{
          flex: 1, alignItems: "center", justifyContent: "center",
          backgroundColor: p.theme.accent,
          borderTopLeftRadius: 4, borderBottomLeftRadius: 4,
          borderTopRightRadius: p.graphql ? 4 : 0,
          borderBottomRightRadius: p.graphql ? 4 : 0,
          paddingHorizontal: 6,
        }}
        hoverStyle={{ backgroundColor: p.theme.accentDark }}
        focusVisibleStyle={{ backgroundColor: p.theme.accentDark }}
      >
        <Text style={{
          color: p.theme.accentContrast, fontSize: 12, fontWeight: 600,
          numberOfLines: 1, opacity: busy() ? 0.45 : 1,
        }}>
          {label()}
        </Text>
        <If when={busy()}>
          <View
            class="animate-spin motion-reduce:animate-none"
            style={{
              position: "absolute", width: 16, height: 16, borderRadius: 8,
              borderWidth: 2, borderColor: p.theme.accentContrast, borderTopColor: "transparent",
            }}
          />
        </If>
      </Button>
    }>
      <View style={{ flex: 1, flexDirection: "row" }}>
        <If when={!!p.model.operation || !!p.model.pending}>
          <QueryButton
            label={p.model.pending ? p.model.alternate : p.model.operation ?? p.model.primary}
            hint={p.model.pending ? p.model.alternate : p.model.primary + "  " + p.model.modifier + " G"}
            svg={p.model.pending ? p.model.icons!.stop : p.model.icons!.run}
            shrink
            color={p.theme.accent}
            hover={p.theme.primaryLight}
            onPress={() => p.act(p.model.pending ? "stop" : "run")}
          />
        </If>
        <If when={!!p.model.save}>
          <QueryButton
            label={p.model.save!}
            hint={p.model.save + "  " + p.model.modifier + " S"}
            svg={p.model.icons!.save}
            color={p.theme.secondary}
            hover={p.theme.primaryLight}
            onPress={() => p.act("save")}
          />
        </If>
      </View>
    </If>
  );
}

function QueryButton(p: {
  svg: string;
  shrink?: boolean;
  label: string;
  hint: string;
  color: string;
  hover: string;
  onPress: () => void;
}) {
  return (
    <Button
      onPress={() => p.onPress()}
      accessibilityLabel={p.label}
      class="cursor-pointer active:opacity-75"
      tooltip={
        <Tooltip style={{ backgroundColor: "#252525", borderRadius: 4, padding: 7 }}>
          <Text style={{ color: "#ffffff", fontSize: 12 }}>{p.hint}</Text>
        </Tooltip>
      }
      style={{
        flexDirection: "row", alignItems: "center", justifyContent: "center",
        flexShrink: p.shrink ? 1 : 0, paddingHorizontal: 10, gap: 6,
      }}
      hoverStyle={{ backgroundColor: p.hover }}
      focusVisibleStyle={{ backgroundColor: p.hover, borderWidth: 1, borderColor: p.color }}
    >
      <Icon size={15} svg={p.svg} color={p.color} />
      <Text style={{ fontSize: 12, fontWeight: 600, color: p.color, flexShrink: 1, numberOfLines: 1 }}>
        {p.label}
      </Text>
    </Button>
  );
}
