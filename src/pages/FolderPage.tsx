import { useParams } from "react-router-dom";
import { FileBrowser } from "@/components/files/FileBrowser";
import { normalizeFolderPath } from "@/lib/utils";

export default function FolderPage() {
  const { "*": path } = useParams();
  const folderPath = path ? normalizeFolderPath(path) : "/";

  return <FileBrowser folderPath={folderPath} mode="drive" />;
}

