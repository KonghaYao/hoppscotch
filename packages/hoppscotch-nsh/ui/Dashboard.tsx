import { Text, View, windowSize } from "nsh";
import { Icon } from "./Icon";

interface DashboardModel {
  title: string;
  empty: string;
  wide: boolean;
  state: "loading" | "empty" | "ready";
  labels: string[];
  icons: string[];
  counts: number[];
}

interface Props {
  model: DashboardModel;
  theme: {
    primaryLight: string;
    secondary: string;
    secondaryDark: string;
    accent: string;
    divider: string;
  };
  act: (value: string) => void;
}

const colors = ["#4ade80", "#f472b6", "#22d3ee", "#fb923c"];

export function Dashboard(p: Props) {
  const cardWidth = () => p.model.wide ? Math.floor((windowSize().width - 24) / 2) : windowSize().width;
  return (
    <View style={{ flex: 1 }}>
      <Text role="header" accessibilityLevel={1} style={{ fontSize: 18, fontWeight: 700, lineHeight: 28, color: p.theme.secondaryDark }}>
        {p.model.title}
      </Text>
      <If when={p.model.state === "loading"}>
        <View
          role="progressbar"
          accessibilityLabel={p.model.title}
          class="animate-spin motion-reduce:animate-none"
          style={{ width: 24, height: 24, alignSelf: "center", marginTop: 24, borderRadius: 12, borderWidth: 2, borderColor: p.theme.divider, borderTopColor: p.theme.accent }}
        />
      </If>
      <If when={p.model.state === "empty"}>
        <Text role="alert" style={{ fontSize: 20, color: p.theme.secondary }}>{p.model.empty}</Text>
      </If>
      <If when={p.model.state === "ready"}>
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 24, paddingVertical: 40 }}>
          <Each of={[0, 1, 2, 3]}>
            {(i) => (
              <View
                style={{
                  flexDirection: "row", alignItems: "center",
                  width: cardWidth(), height: 192, gap: 24,
                  paddingHorizontal: cardWidth() >= 390 ? 64 : 24,
                  backgroundColor: p.theme.primaryLight, borderRadius: 6,
                }}
              >
                <Icon svg={p.model.icons[i()]} color={colors[i()]} size={48} />
                <View style={{ flex: 1, gap: 8 }}>
                  <Text style={{ fontSize: 36, fontWeight: 600, color: p.theme.secondaryDark }}>
                    {String(p.model.counts[i()])}
                  </Text>
                  <Text style={{ fontSize: 12, fontWeight: 700, color: p.theme.secondary }}>
                    {p.model.labels[i()]}
                  </Text>
                </View>
              </View>
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}
