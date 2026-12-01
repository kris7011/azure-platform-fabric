/** A text field, because the native month picker is missing in some browsers. */
export function PeriodField({ value, onChange }: { value: string; onChange: (period: string) => void }) {
  return (
    <label className="inline">
      Billing month
      <input
        defaultValue={value}
        pattern="[0-9]{4}-(0[1-9]|1[0-2])"
        inputMode="numeric"
        placeholder="YYYY-MM"
        aria-label="Billing month as YYYY-MM"
        onChange={(event) => {
          if (event.target.validity.valid && event.target.value) onChange(event.target.value);
        }}
      />
    </label>
  );
}
