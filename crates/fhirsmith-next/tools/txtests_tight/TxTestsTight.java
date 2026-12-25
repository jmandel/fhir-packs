import java.util.HashSet;
import java.util.Set;

import org.hl7.fhir.model.ModelContext;
import org.hl7.fhir.model.utilities.formats.OutputStyle;
import org.hl7.fhir.standalone.terminology.client.TerminologyClientContext;
import org.hl7.fhir.utilities.CommaSeparatedStringBuilder;
import org.hl7.fhir.utilities.Utilities;
import org.hl7.fhir.utilities.http.ManagedWebAccess;
import org.hl7.fhir.utilities.json.model.JsonObject;
import org.hl7.fhir.utilities.json.parser.JsonParser;
import org.hl7.fhir.validation.special.TxTester;

/**
 * The validator's txTests command (TxTestsCommand.call, validator 7.0.6) with one difference:
 * TxTester is constructed with tight = true, as the validator's own server mode does
 * (TxTestHTTPHandler.ServerTxTester, the /txTest endpoints FHIRsmith's CI uses). With tight =
 * false, the command line's setting, TxTesterScrubbers removes every absolute-URL extension that
 * is not on its list from the server's answer before it is compared, expansion-issue among them
 * (hapifhir/org.hl7.fhir.core#2880). Nothing in the jar is changed.
 *
 * usage: TxTestsTight TESTS_FOLDER SERVER OUTPUT EXTERNALS [MODE...]
 */
public class TxTestsTight {
  public static void main(String[] args) throws Exception {
    System.setProperty("slf4j.internal.verbosity", "WARN");
    TerminologyClientContext.setCanUseCacheId(true); // as ValidatorCli.main
    ManagedWebAccess.loadFromFHIRSettings(); // as ManagedWebAccessOptions.applyOptions (CLI.coordinateFhirSettings)
    JsonObject externals = JsonParser.parseObjectFromFile(args[3]);
    TxTester tester = new TxTester(new TxTester.InternalTxLoader(ModelContext.fullCoreContext(), args[0]),
        args[1], true, externals, null);
    tester.setExternalsName(args[3]);
    Set<String> modes = new HashSet<>();
    modes.add("general");
    for (int i = 4; i < args.length; i++) {
      modes.add(args[i]);
    }
    System.out.println("Testing Modes: " + CommaSeparatedStringBuilder.join(" | ", Utilities.sorted(modes)));
    boolean ok = tester.setOutput(args[2]).execute(modes, null, null);
    new org.hl7.fhir.model.core.formats.JsonParser(ModelContext.fullCoreContext())
        .setOutputStyle(OutputStyle.PRETTY)
        .composeFile(Utilities.path(args[2], "report.json"), tester.getTestReport());
    System.out.println("Terminology tests completed " + (ok ? "successfully" : "with failures"));
    System.exit(ok ? 0 : 1);
  }
}
