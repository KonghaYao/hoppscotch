import { Image, Scroll, Text, View, type ViewStyle } from "nsh";
import { Link } from "nsh/base";
import { Icon } from "./Icon";

interface Props {
  admin: boolean;
  realtime: boolean;
  model: {
    active: string;
    paths: string[];
    hrefs: string[];
    labels: string[];
    icons: string[];
    brand?: string;
    logo?: string;
    expanded?: boolean;
    mobile?: boolean;
  };
  theme: {
    primary: string;
    primaryLight: string;
    primaryDark: string;
    secondary: string;
    secondaryDark: string;
    accent: string;
    divider: string;
  };
  act: (path: string) => void;
}

// Keep selection driven by the committed route. Navigation guards, shortcuts,
// nested pages and browser history can all change it without a press.
function isCurrent(path: string, active: string) {
  return active === path || (path !== "/" && active.startsWith(path + "/"));
}

function Destinations(p: Props) {
  const horizontal = () => p.realtime || p.model.mobile;
  function layout(): ViewStyle {
    if (p.realtime) return { flexDirection: "row", paddingHorizontal: 16, height: "100%", gap: 8 };
    if (p.admin) return {
      flexDirection: "row", height: 56, paddingHorizontal: 20, gap: 12,
      justifyContent: p.model.expanded ? "flex-start" : "center",
    };
    return {
      flexDirection: "column", gap: 8,
      ...(p.model.mobile ? { flex: 1, height: "100%" } : { height: p.model.expanded ? 68 : 48 }),
    };
  }
  return (
    <Each of={p.model.paths}>
      {(path, index) => {
        const selected = () => isCurrent(path(), p.model.active);
        const label = () => p.model.labels[index()];
        const ink = () => selected() ? p.theme.secondaryDark : p.theme.secondary;
        return (
          <Link
            href={p.model.hrefs[index()]}
            openWith="app"
            onOpen={() => p.act(path())}
            title={label()}
            current={selected()}
            accessibilityLabel={label()}
            style={{
              alignItems: "center", justifyContent: "center",
              backgroundColor: selected() && !p.realtime ? p.theme.primaryLight : p.theme.primary,
              ...layout(),
            }}
            hoverStyle={{ backgroundColor: p.theme.primaryDark }}
            focusVisibleStyle={{ borderWidth: 2, borderColor: p.theme.accent }}
          >
            <Icon svg={p.model.icons[index()]} color={ink()} size={16} />
            <If when={p.model.expanded || p.realtime}>
              <Text style={{
                color: ink(), fontSize: p.admin || p.realtime ? 12 : 10,
                fontWeight: p.admin ? 700 : 500, numberOfLines: 1, flexShrink: 1,
              }}>{label()}</Text>
            </If>
            <If when={selected()}>
              <View style={{
                position: "absolute", left: 0, bottom: 0, backgroundColor: p.theme.accent,
                ...(horizontal() ? { right: 0, height: 2 } : { top: 0, width: 2 }),
              }} />
            </If>
          </Link>
        );
      }}
    </Each>
  );
}

export function Navigation(p: Props) {
  if (p.realtime) {
    return (
      <Scroll horizontal scrollbar={false} role="navigation"
        style={{ flex: 1, backgroundColor: p.theme.primary }}
        contentStyle={{ flexDirection: "row", height: "100%" }}>
        <Destinations {...p} />
      </Scroll>
    );
  }
  return (
    <View role="navigation" style={{
      flex: 1, flexDirection: p.model.mobile ? "row" : "column",
      backgroundColor: p.theme.primary,
    }}>
      <If when={p.admin}>
        <Link
          href={p.model.hrefs[0]}
          openWith="app"
          onOpen={() => p.act(p.model.paths[0])}
          accessibilityLabel={p.model.brand}
          style={{ flexDirection: "row", height: 64, alignItems: "center", paddingHorizontal: 16, gap: 16 }}
          focusVisibleStyle={{ borderWidth: 2, borderColor: p.theme.accent }}
        >
          <Image src={p.model.logo} style={{ width: 28, height: 28 }} />
          <If when={p.model.expanded}>
            <Text style={{ color: p.theme.secondaryDark, fontSize: 12, fontWeight: 600 }}>{p.model.brand}</Text>
          </If>
        </Link>
      </If>
      <Destinations {...p} />
    </View>
  );
}
