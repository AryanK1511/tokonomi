import { HttpError } from "@/api/http";

export function saveError(error: Error) {
  if (error instanceof HttpError) {
    if (error.status === 409 || error.status === 428)
      return "The settings changed on disk. Close and reopen this editor to load the current version.";
    if (
      typeof error.body === "object" &&
      error.body &&
      "error" in error.body &&
      typeof error.body.error === "string"
    )
      return error.body.error;
  }
  return error.message;
}
