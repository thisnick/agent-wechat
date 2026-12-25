/** Translated user-facing error from an Official Account mutation operation. */
export class OfficialAccountActionError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "OfficialAccountActionError";
  }
}
