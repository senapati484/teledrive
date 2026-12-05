import { useParams } from "react-router-dom";
import { FileBrowser } from "@/components/files/FileBrowser";
import { normalizeFolderPath } from "@/lib/utils";

interface DriveBrowserPageProps {
  root?: boolean;
}

export default function DriveBrowserPage({ root = false }: DriveBrowserPageProps) {
  const { "*": path } = useParams();
  const folderPath = root ? "/" : path ? normalizeFolderPath(path) : "/";

  return <FileBrowser folderPath={folderPath} mode="drive" />;
}
