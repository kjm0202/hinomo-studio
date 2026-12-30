import { Layout, LayoutContent, VStack } from "@astryxdesign/core/Layout";
import { Heading, Text } from "@astryxdesign/core/Text";
import { useTranslation } from "../lib/language";

const sections = [
  { title: "quickStart", topics: ["startInstall", "startPreview", "startRun"] },
  { title: "engineGuide", topics: ["guideWatermark", "guideMosaic", "guideUpscale", "guideSpeech"] },
  { title: "safetyGuide", topics: ["guidePrivate", "privacy", "guideRecovery", "guideStorage", "guideHistory", "guideQueue"] },
  { title: "faq", topics: ["guideFfmpeg", "guideMemory", "guideDry"] },
] as const;

const macSections = [
  { title: "macTitle", topics: ["macInstall", "macPreview", "macExport"] },
  { title: "engineGuide", topics: ["macMask", "macDiffuWarning", "macDiffuLicense", "macMosaic", "macLtxRequirements", "macUpscale", "macSpeech", "macCodec", "macLimits"] },
  { title: "macRecovery", topics: ["macPrivate", "guideStorage", "guideHistory", "macQueue"] },
  { title: "faq", topics: ["macFfmpeg", "macVideoMissing", "macPressure"] },
] as const;

export default function HelpPage({ mac = false }: { mac?: boolean }) {
  const t = useTranslation();
  return (
    <Layout contentWidth={960}>
      <LayoutContent role="main">
        <VStack gap={5}>
          <Heading level={1}>{t("help")}</Heading>
          {(mac ? macSections : sections).map(({ title, topics }) => (
            <VStack key={title} gap={2}>
              <Heading level={2}>{t(title)}</Heading>
              {topics.map(topic => <Text key={topic} as="p">{t(topic)}</Text>)}
            </VStack>
          ))}
        </VStack>
      </LayoutContent>
    </Layout>
  );
}
